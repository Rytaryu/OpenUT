//! A restart carries row numbers, never another copy of private tracker identities.

use std::fmt;

use openut_core::tracker::Serial;
use openut_dongle::decode::TrackerAddress;
use openut_runtime::Slot;
use serde::{Deserialize, Serialize};

use crate::tracker_names::TrackerNames;

pub const LIVE_MS: u64 = 1_000;
pub const ATTACH_MS: u64 = 3_000;
pub const MAX_AGE_MS: i64 = 30_000;
pub const UPDATE_MAX_AGE_MS: i64 = 120_000;
pub const SKEW_MS: i64 = 2_000;
const MAX_BYTES: usize = 65_536;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Prepared {
    rows: Vec<Row>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Row {
    slot: u8,
    number: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    firmware: Option<String>,
    host: bool,
    wifi_connected: bool,
}

/// Only the intended successor may consume a handoff; versions are public metadata.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Target {
    Restart(u64),
    Update(String),
}

impl Target {
    fn valid(&self) -> bool {
        match self {
            Self::Restart(generation) => *generation != 0,
            Self::Update(version) => semver::Version::parse(version).is_ok(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: u8,
    written_at_utc_ms: i64,
    target: Target,
    rows: Vec<Row>,
}

/// Only used in memory while selecting rows from the closing connection state.
pub(crate) struct Observation {
    pub slot: Slot,
    pub last_report_ms: Option<u64>,
    pub departed: bool,
    pub serial: Option<Serial>,
    pub address: Option<TrackerAddress>,
    pub firmware: Option<String>,
    pub host: bool,
    pub wifi_connected: bool,
}

impl Prepared {
    pub(crate) fn collect(
        at_ms: u64,
        names: &TrackerNames,
        observations: impl IntoIterator<Item = Observation>,
    ) -> Self {
        let mut rows = Vec::new();
        for observation in observations {
            if observation.departed
                || observation
                    .last_report_ms
                    .is_none_or(|last| last > at_ms || at_ms.saturating_sub(last) > LIVE_MS)
            {
                continue;
            }
            let Some((serial, address)) = observation.serial.zip(observation.address) else {
                continue;
            };
            let Some(number) = names.handoff_number(&serial.0, address) else {
                continue;
            };
            rows.push(Row {
                slot: observation.slot.number(),
                number,
                firmware: observation.firmware.filter(|value| valid_firmware(value)),
                host: observation.host,
                wifi_connected: !observation.host && observation.wifi_connected,
            });
        }
        rows.sort_by_key(|row| row.slot);
        Self { rows }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn encode(&self, written_at_utc_ms: i64, generation: u64) -> Result<Vec<u8>, Rejected> {
        self.encode_for(written_at_utc_ms, &Target::Restart(generation))
    }

    pub fn encode_for(&self, written_at_utc_ms: i64, target: &Target) -> Result<Vec<u8>, Rejected> {
        if !target.valid() {
            return Err(Rejected::Generation);
        }
        serde_json::to_vec(&File {
            schema: 2,
            written_at_utc_ms,
            target: target.clone(),
            rows: self.rows.clone(),
        })
        .map_err(|_| Rejected::Format)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejected {
    Format,
    Stale,
    Future,
    Generation,
}

impl Rejected {
    pub fn message(self) -> &'static str {
        match self {
            Self::Format => "起動し直す前の名乗りを使いませんでした（読み取れない形式）。",
            Self::Stale => "起動し直す前の名乗りを使いませんでした（30 秒より前）。",
            Self::Future => "起動し直す前の名乗りを使いませんでした（未来の時刻）。",
            Self::Generation => "再起動前の機器情報を使いませんでした（受け渡す先が異なる）。",
        }
    }
}

pub(crate) struct Identity {
    pub serial: Serial,
    pub firmware: Option<String>,
    pub host: bool,
    pub wifi_connected: bool,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity([redacted])")
    }
}

struct Candidate {
    identity: Identity,
    address: TrackerAddress,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Summary {
    pub used: usize,
    pub connection_first: usize,
    pub no_report: usize,
    pub different_identifier: usize,
}

impl Summary {
    pub fn message(self) -> String {
        format!(
            "起動し直す前の名乗り: {} 台に使いました。{} 台には使いませんでした（接続の知らせが先 {}、報告が来ない {}、識別子が合わない {}）。",
            self.used,
            self.connection_first + self.no_report + self.different_identifier,
            self.connection_first,
            self.no_report,
            self.different_identifier,
        )
    }
}

pub(crate) struct Candidates {
    slots: [Option<Candidate>; Slot::COUNT],
    started_at_ms: Option<u64>,
    summary: Summary,
    finished: bool,
}

impl Default for Candidates {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            started_at_ms: None,
            summary: Summary::default(),
            finished: true,
        }
    }
}

impl fmt::Debug for Candidates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidates")
            .field("remaining", &self.slots.iter().flatten().count())
            .field("summary", &self.summary)
            .finish()
    }
}

impl Candidates {
    pub(crate) fn read(
        bytes: &[u8],
        now_utc_ms: i64,
        generation: Option<u64>,
        names: &TrackerNames,
    ) -> Result<Self, Rejected> {
        let target = generation
            .map(Target::Restart)
            .ok_or(Rejected::Generation)?;
        Self::read_for(bytes, now_utc_ms, &target, names)
    }

    pub(crate) fn read_for(
        bytes: &[u8],
        now_utc_ms: i64,
        target: &Target,
        names: &TrackerNames,
    ) -> Result<Self, Rejected> {
        if bytes.len() > MAX_BYTES {
            return Err(Rejected::Format);
        }
        let file: File = serde_json::from_slice(bytes).map_err(|_| Rejected::Format)?;
        if file.schema != 2 || file.rows.len() > Slot::COUNT {
            return Err(Rejected::Format);
        }
        if !target.valid() || !file.target.valid() || file.target != *target {
            return Err(Rejected::Generation);
        }
        if file.written_at_utc_ms > now_utc_ms.saturating_add(SKEW_MS) {
            return Err(Rejected::Future);
        }
        let max_age_ms = match target {
            Target::Restart(_) => MAX_AGE_MS,
            Target::Update(_) => UPDATE_MAX_AGE_MS,
        };
        if now_utc_ms.saturating_sub(file.written_at_utc_ms) > max_age_ms {
            return Err(Rejected::Stale);
        }
        let mut candidates = Self {
            finished: false,
            ..Self::default()
        };
        let mut seen_slots = [false; Slot::COUNT];
        let mut seen_numbers = std::collections::BTreeSet::new();
        for row in file.rows {
            let Some(slot) = Slot::new(row.slot) else {
                return Err(Rejected::Format);
            };
            if std::mem::replace(&mut seen_slots[slot.index()], true)
                || !seen_numbers.insert(row.number)
                || row
                    .firmware
                    .as_ref()
                    .is_some_and(|value| !valid_firmware(value))
                || (row.host && row.wifi_connected)
            {
                return Err(Rejected::Format);
            }
            let Some((serial, address)) = names.handoff_identity(row.number) else {
                continue;
            };
            candidates.slots[slot.index()] = Some(Candidate {
                identity: Identity {
                    serial: Serial(serial),
                    firmware: row.firmware,
                    host: row.host,
                    wifi_connected: row.wifi_connected,
                },
                address,
            });
        }
        if candidates
            .slots
            .iter()
            .flatten()
            .filter(|candidate| candidate.identity.host)
            .count()
            > 1
        {
            for candidate in candidates.slots.iter_mut().flatten() {
                candidate.identity.host = false;
            }
        }
        Ok(candidates)
    }

    pub(crate) fn start(&mut self, at_ms: u64) {
        self.started_at_ms.get_or_insert(at_ms);
    }

    pub(crate) fn notice(&mut self, slot: Slot) {
        if self.slots[slot.index()].take().is_some() {
            self.summary.connection_first += 1;
        }
    }

    pub(crate) fn take(
        &mut self,
        at_ms: u64,
        slot: Slot,
        address: Option<TrackerAddress>,
    ) -> Option<Identity> {
        let started = self.started_at_ms?;
        if at_ms.saturating_sub(started) > ATTACH_MS {
            return None;
        }
        let candidate = self.slots[slot.index()].take()?;
        if Some(candidate.address) != address {
            self.summary.different_identifier += 1;
            return None;
        }
        self.summary.used += 1;
        Some(candidate.identity)
    }

    pub(crate) fn expire(&mut self, at_ms: u64) -> Option<Summary> {
        if self.finished
            || self
                .started_at_ms
                .is_none_or(|start| at_ms.saturating_sub(start) <= ATTACH_MS)
        {
            return None;
        }
        self.finished = true;
        for candidate in &mut self.slots {
            if candidate.take().is_some() {
                self.summary.no_report += 1;
            }
        }
        Some(self.summary)
    }
}

fn valid_firmware(value: &str) -> bool {
    value.len() <= 32
        && value.bytes().any(|byte| byte.is_ascii_digit())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
}

#[cfg(test)]
mod tests;
