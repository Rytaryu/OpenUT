use std::fmt;

use crate::{CommandId, Report, SetupIntent, TrackerAddress, TrackerBuilder, tracker_builder};

use super::AssemblyError;
use super::dongle::assemble_text_report;

#[derive(Clone, Copy, Debug)]
pub enum CameraRate {
    Hz50,
    Hz60,
}

#[derive(Clone, Copy, Debug)]
pub enum FwStage {
    BeforeTracking,
    AfterWifi,
}

#[derive(Clone, Copy, Debug)]
pub enum TrackingRole {
    Host,
    Client,
}

/// The fixed commands needed by the user-initiated tracker map setup flow.
#[derive(Clone, Copy, Debug)]
pub enum SetupCommand {
    IdentifyTracker,
    EnterMapCreationMode,
    SetScanCenter,
    StartLowScan,
    StartHighScan,
    EndScan,
    SaveMap,
}

impl SetupCommand {
    pub const fn id(self) -> CommandId {
        match self {
            Self::IdentifyTracker => CommandId::Tc50,
            Self::EnterMapCreationMode => CommandId::Tc02m,
            Self::SetScanCenter | Self::StartLowScan | Self::StartHighScan | Self::EndScan => {
                CommandId::Tc34
            }
            Self::SaveMap => CommandId::Tc33,
        }
    }
}

pub(crate) fn build_setup_intent(
    intent: SetupIntent,
    address: TrackerAddress,
    country: [u8; 2],
) -> Result<Vec<Report>, AssemblyError> {
    let builder = tracker_builder(intent.id()).ok_or(AssemblyError::CommandMismatch)?;
    let command = match intent {
        SetupIntent::Fw2 => {
            return builder.build(address, TrackerCommand::FwStage(FwStage::BeforeTracking));
        }
        SetupIntent::WifiCountry => {
            return builder.build(address, TrackerCommand::WifiCountry(country));
        }
        SetupIntent::Identify => SetupCommand::IdentifyTracker,
        SetupIntent::StartMapping => SetupCommand::EnterMapCreationMode,
        SetupIntent::SetCenter => SetupCommand::SetScanCenter,
        SetupIntent::StartLowScan => SetupCommand::StartLowScan,
        SetupIntent::StartHighScan => SetupCommand::StartHighScan,
        SetupIntent::EndScan => SetupCommand::EndScan,
        SetupIntent::SaveMap => SetupCommand::SaveMap,
    };
    builder
        .build_setup(address, command)
        .map(|report| vec![report])
}

/// Borrowed Wi-Fi fields; Ws and Wt carry successive parts of the network name.
pub struct WifiSecret<'a> {
    frequency_mhz: u16,
    network_name: &'a str,
    network_suffix: &'a str,
    password: &'a str,
}

impl<'a> WifiSecret<'a> {
    pub const fn new(
        frequency_mhz: u16,
        network_name: &'a str,
        network_suffix: &'a str,
        password: &'a str,
    ) -> Self {
        Self {
            frequency_mhz,
            network_name,
            network_suffix,
            password,
        }
    }

    fn reports(&self, target: TrackerAddress) -> Result<Vec<Report>, AssemblyError> {
        if self.network_suffix.is_empty() {
            return Err(AssemblyError::InvalidWifiAuxiliary);
        }
        Ok(vec![
            assemble_text_report(target, "Wf", &self.frequency_mhz.to_string())?,
            assemble_text_report(target, "Ws", self.network_name)?,
            assemble_text_report(target, "Wt", self.network_suffix)?,
            assemble_text_report(target, "Wp", self.password)?,
        ])
    }
}

impl fmt::Debug for WifiSecret<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WifiSecret(<redacted>)")
    }
}

impl fmt::Display for WifiSecret<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WifiSecret(<redacted>)")
    }
}

#[derive(Debug)]
pub enum TrackerCommand<'a> {
    PowerOff,
    TrackingMode(TrackingRole),
    AssignNumber(u8),
    SyncClock(u64),
    CameraRate(CameraRate),
    Atw,
    FwStage(FwStage),
    DisableAutoSleep,
    /// The fixed TC-14 `WS` sent during a host handover.
    WifiHandover,
    /// The fixed TC-22 `WH` sent to a known inherited host without Wi-Fi details.
    HostWifiQuery,
    WifiCountry([u8; 2]),
    Wifi(&'a WifiSecret<'a>),
}

impl TrackerCommand<'_> {
    pub const fn id(&self) -> CommandId {
        match self {
            Self::PowerOff => CommandId::Tc41,
            Self::TrackingMode(_) => CommandId::Tc02,
            Self::AssignNumber(_) => CommandId::Tc05,
            Self::SyncClock(_) => CommandId::Tc06,
            Self::CameraRate(_) => CommandId::Tc07,
            Self::Atw => CommandId::Tc08,
            Self::FwStage(_) => CommandId::Tc09,
            Self::DisableAutoSleep => CommandId::Tc10,
            Self::WifiHandover => CommandId::Tc14,
            Self::HostWifiQuery => CommandId::Tc22,
            Self::WifiCountry(_) => CommandId::Tc11,
            Self::Wifi(_) => CommandId::Tc12,
        }
    }
}

impl TrackerBuilder {
    /// Builds one tracker report, or the four ordered reports for TC-12.
    pub fn build(
        self,
        target: TrackerAddress,
        command: TrackerCommand<'_>,
    ) -> Result<Vec<Report>, AssemblyError> {
        if command.id() != self.id() {
            return Err(AssemblyError::CommandMismatch);
        }

        let report = match command {
            TrackerCommand::PowerOff => assemble_text_report(target, "APF", "")?,
            TrackerCommand::TrackingMode(TrackingRole::Host) => {
                assemble_text_report(target, "ATM21", "")?
            }
            TrackerCommand::TrackingMode(TrackingRole::Client) => {
                assemble_text_report(target, "ATM11", "")?
            }
            TrackerCommand::AssignNumber(slot) => {
                if slot >= 5 {
                    return Err(AssemblyError::SlotOutOfRange);
                }
                assemble_text_report(target, "ANI", &slot.to_string())?
            }
            TrackerCommand::SyncClock(seconds) => {
                assemble_text_report(target, "ATS", &seconds.to_string())?
            }
            TrackerCommand::CameraRate(CameraRate::Hz50) => {
                assemble_text_report(target, "ACF50", "")?
            }
            TrackerCommand::CameraRate(CameraRate::Hz60) => {
                assemble_text_report(target, "ACF60", "")?
            }
            TrackerCommand::Atw => assemble_text_report(target, "ATW", "")?,
            TrackerCommand::FwStage(FwStage::BeforeTracking) => {
                assemble_text_report(target, "FW2", "")?
            }
            TrackerCommand::FwStage(FwStage::AfterWifi) => assemble_text_report(target, "FW1", "")?,
            TrackerCommand::DisableAutoSleep => assemble_text_report(target, "pAS_TS0", "")?,
            TrackerCommand::WifiHandover => assemble_text_report(target, "WS", "")?,
            TrackerCommand::HostWifiQuery => assemble_text_report(target, "WH", "")?,
            TrackerCommand::WifiCountry(country) => {
                let country = std::str::from_utf8(&country)
                    .ok()
                    .filter(|value| value.bytes().all(|byte| byte.is_ascii_alphabetic()))
                    .ok_or(AssemblyError::InvalidCountry)?;
                assemble_text_report(target, "Wc", country)?
            }
            TrackerCommand::Wifi(info) => return info.reports(target),
        };
        Ok(vec![report])
    }

    /// Builds one report for a setup action; the setup flow controls when to send it.
    pub fn build_setup(
        self,
        target: TrackerAddress,
        command: SetupCommand,
    ) -> Result<Report, AssemblyError> {
        if command.id() != self.id() {
            return Err(AssemblyError::CommandMismatch);
        }
        let text = match command {
            SetupCommand::IdentifyTracker => "AHT1,1,1,1",
            SetupCommand::EnterMapCreationMode => "ATM20",
            SetupCommand::SetScanCenter => "pMS_SC",
            SetupCommand::StartLowScan => "pMS_ILA",
            SetupCommand::StartHighScan => "pMS_IHA",
            SetupCommand::EndScan => "pMS_ES",
            SetupCommand::SaveMap => "ALE",
        };
        assemble_text_report(target, text, "")
    }
}
