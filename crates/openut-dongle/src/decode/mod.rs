//! Decode received dongle reports without performing device I/O.

use std::collections::BTreeMap;

use crate::record::TrackerLabel;

pub(crate) mod addr;
mod pose;
pub(crate) mod rf_status;
mod text;

pub use addr::TrackerAddress;
pub(crate) use pose::POSE_SIZE;
pub use pose::PoseSample;
pub use rf_status::SlotStatus;
pub(crate) use text::WifiFieldShape;
pub use text::{DeviceInfoField, Redactable, TrackerMessage, TrackerStatusSubject, WifiSecret};
pub(crate) use text::{tracker_status_fields, unknown_numeric_prefix};

pub(crate) const PAIRING: u8 = 0x18;
const SLOT_COMMAND_REPLY: u8 = 0x1d;
pub(crate) const RF_STATUS: u8 = 0x1e;
pub(crate) const TRACKER_DATA: u8 = 0x28;
const UNCLASSIFIED_REPORT: u8 = 0x29;
pub(crate) const TRACKER_TEXT: u16 = 0x0101;
pub(crate) const TRACKER_POSE: u16 = 0x0110;
const LABELS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";

#[derive(Clone, Debug, PartialEq)]
pub enum DongleEvent {
    Pair {
        tracker: TrackerLabel,
        unpaired: bool,
    },
    Text {
        tracker: TrackerLabel,
        message: TrackerMessage,
    },
    Pose {
        tracker: TrackerLabel,
        sample: PoseSample,
    },
    RfStatus {
        slots: [SlotStatus; 5],
    },
    OtherTrackerData {
        tracker: TrackerLabel,
        kind: u16,
        len: usize,
    },
    Unknown {
        report_type: u8,
        len: usize,
    },
    Malformed {
        report_type: u8,
        reason: &'static str,
    },
}

/// A decoded event with optional Wi-Fi data for in-memory runtime processing.
#[derive(Debug)]
pub struct DecodedReport {
    pub event: DongleEvent,
    pub wifi_secret: Option<WifiSecret>,
}

/// Names trackers in first-seen order for one input stream.
#[derive(Default)]
pub struct Decoder {
    labels: BTreeMap<TrackerAddress, TrackerLabel>,
    tracker_addresses: [Option<TrackerAddress>; 5],
    anonymized: bool,
}

impl Decoder {
    pub(crate) fn for_recording(anonymized: bool) -> Self {
        Self {
            anonymized,
            ..Self::default()
        }
    }

    /// Decode without retaining the raw fields of a Wi-Fi host notice in the event.
    pub fn decode(&mut self, bytes: &[u8]) -> DongleEvent {
        let report = normalize(bytes);
        let Some(&report_type) = report.first() else {
            return DongleEvent::Malformed {
                report_type: 0,
                reason: "missing report type",
            };
        };
        let event = match report_type {
            PAIRING => self.pairing(report),
            TRACKER_DATA => self.tracker_data(report),
            RF_STATUS => rf_status::decode(report).map(|slots| DongleEvent::RfStatus { slots }),
            _ => Ok(DongleEvent::Unknown {
                report_type,
                len: report.len(),
            }),
        };
        let event = event.unwrap_or_else(|reason| DongleEvent::Malformed {
            report_type,
            reason,
        });
        if !self.anonymized {
            self.observe_tracker_address(report, &event);
        }
        event
    }

    /// Decode for runtime processing. Replay and export use the payload-free event instead.
    pub fn decode_with_secrets(&mut self, bytes: &[u8]) -> DecodedReport {
        let event = self.decode(bytes);
        let wifi_secret = if !self.anonymized
            && matches!(
                &event,
                DongleEvent::Text {
                    message: TrackerMessage::WifiHostInfo,
                    ..
                }
            ) {
            payload_of_kind(bytes, TRACKER_TEXT).and_then(text::wifi_secret)
        } else {
            None
        };
        DecodedReport { event, wifi_secret }
    }

    /// The latest tracker-data address observed for an estimated slot (0 through 4).
    ///
    /// This is not a connection check. An anonymized recording never supplies an address.
    pub fn tracker_address(&self, slot: u8) -> Option<TrackerAddress> {
        self.tracker_addresses
            .get(usize::from(slot))
            .copied()
            .flatten()
    }

    fn observe_tracker_address(&mut self, report: &[u8], event: &DongleEvent) {
        let disconnected = match event {
            DongleEvent::Pair { unpaired: true, .. }
            | DongleEvent::Text {
                message: TrackerMessage::PowerOff | TrackerMessage::Reset,
                ..
            } => true,
            DongleEvent::Text { .. }
            | DongleEvent::Pose { .. }
            | DongleEvent::OtherTrackerData { .. } => false,
            _ => return,
        };
        let Some(address) = addr::report_address(report).map(TrackerAddress::from_address) else {
            return;
        };
        let Some(slot) = address.slot_index() else {
            return;
        };
        let current = &mut self.tracker_addresses[slot];
        if !disconnected {
            *current = Some(address);
        } else if *current == Some(address) {
            *current = None;
        }
    }

    /// The slot encoded in the address is an estimate. It is not tracker identity.
    pub fn slot_hint(&self, tracker: TrackerLabel) -> Option<u8> {
        self.address_for_label(tracker)
            .map(TrackerAddress::slot_hint)
    }

    /// The opaque identifier associated with a live decoder label.
    ///
    /// An anonymized recording never supplies an identifier.
    pub fn tracker_identifier(&self, tracker: TrackerLabel) -> Option<TrackerAddress> {
        if self.anonymized {
            return None;
        }
        self.address_for_label(tracker)
    }

    fn address_for_label(&self, tracker: TrackerLabel) -> Option<TrackerAddress> {
        self.labels
            .iter()
            .find_map(|(&id, &label)| (label == tracker).then_some(id))
    }

    /// A tracker data header can identify a receipt even if its payload is unusable.
    pub(crate) fn tracker_data_label(&mut self, bytes: &[u8]) -> Option<TrackerLabel> {
        let header = normalize(bytes).get(..12)?;
        if header[0] != TRACKER_DATA {
            return None;
        }
        self.tracker_label(header).ok()
    }

    fn pairing(&mut self, report: &[u8]) -> Result<DongleEvent, &'static str> {
        let report = declared_report(report)?;
        if !(12..=64).contains(&report.len()) {
            return Err("pairing report length outside 12..=64");
        }
        let unpaired = match report.get(5) {
            Some(0) => false,
            Some(1) => true,
            _ => return Err("invalid unpaired flag"),
        };
        let tracker = self.tracker_label(report)?;
        Ok(DongleEvent::Pair { tracker, unpaired })
    }

    fn tracker_data(&mut self, report: &[u8]) -> Result<DongleEvent, &'static str> {
        let (kind, payload) = tracker_payload(report)?;
        match kind {
            TRACKER_TEXT => {
                let message = text::decode(payload)?;
                let tracker = self.tracker_label(report)?;
                Ok(DongleEvent::Text { tracker, message })
            }
            TRACKER_POSE => {
                let sample = pose::decode(payload)?;
                let tracker = self.tracker_label(report)?;
                Ok(DongleEvent::Pose { tracker, sample })
            }
            _ => Ok(DongleEvent::OtherTrackerData {
                tracker: self.tracker_label(report)?,
                kind,
                len: payload.len(),
            }),
        }
    }

    pub(crate) fn tracker_label(&mut self, report: &[u8]) -> Result<TrackerLabel, &'static str> {
        let address = addr::report_address(report).ok_or("short tracker address")?;
        let id = TrackerAddress::from_address(address);
        let exported = self
            .anonymized
            .then(|| addr::anonymized_label(address))
            .flatten();
        if let Some(&label) = self.labels.get(&id) {
            if exported.is_some_and(|exported| exported != label) {
                return Err("conflicting tracker label in export");
            }
            return Ok(label);
        }
        let is_available =
            |candidate: &TrackerLabel| !self.labels.values().any(|label| candidate == label);
        let label = if let Some(label) = exported {
            if !is_available(&label) {
                return Err("conflicting tracker label in export");
            }
            label
        } else {
            LABELS
                .iter()
                .map(|&letter| TrackerLabel(char::from(letter)))
                .find(is_available)
                .ok_or("tracker label capacity exhausted")?
        };
        self.labels.insert(id, label);
        Ok(label)
    }
}

fn tracker_payload(report: &[u8]) -> Result<(u16, &[u8]), &'static str> {
    let header = report
        .first_chunk::<12>()
        .ok_or("short tracker report header")?;
    let kind = u16::from_le_bytes([header[9], header[10]]);
    let len = usize::from(header[11]);
    let payload = report.get(12..12 + len).ok_or("short tracker payload")?;
    Ok((kind, payload))
}

pub(crate) fn wifi_field_shapes(bytes: &[u8]) -> Option<Vec<WifiFieldShape>> {
    text::wifi_field_shapes(payload_of_kind(bytes, TRACKER_TEXT)?)
}

pub(crate) fn pose_payload(bytes: &[u8]) -> Option<&[u8]> {
    payload_of_kind(bytes, TRACKER_POSE)
}

fn payload_of_kind(bytes: &[u8], expected_kind: u16) -> Option<&[u8]> {
    let report = normalize(bytes);
    if report.first().copied() != Some(TRACKER_DATA) {
        return None;
    }
    let (kind, payload) = tracker_payload(report).ok()?;
    (kind == expected_kind).then_some(payload)
}

pub(crate) fn normalize(bytes: &[u8]) -> &[u8] {
    if matches!(
        bytes,
        [
            0,
            PAIRING | SLOT_COMMAND_REPLY | RF_STATUS | TRACKER_DATA | UNCLASSIFIED_REPORT,
            ..
        ]
    ) {
        &bytes[1..]
    } else {
        bytes
    }
}

pub(crate) fn declared_report(report: &[u8]) -> Result<&[u8], &'static str> {
    let len = report.get(1).copied().ok_or("missing report length")?;
    report.get(..usize::from(len)).ok_or("short report")
}

#[cfg(test)]
mod tests {
    use super::{Decoder, DongleEvent, TrackerMessage, wifi_field_shapes};

    fn text_report(text: &[u8]) -> Vec<u8> {
        let length = u8::try_from(text.len()).expect("synthetic report fits the length field");
        let mut report = vec![0, 0x28, 0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x01, length];
        report.extend_from_slice(text);
        report.push(0xff);
        report
    }

    #[test]
    fn wifi_shape_uses_declared_text_ignores_slot_and_preserves_empty_fields() {
        let shape = wifi_field_shapes(&text_report(b"3WHdemo,,42,-2,")).expect("synthetic WH");
        assert_eq!(
            shape
                .iter()
                .map(|field| (field.digits_only, field.len))
                .collect::<Vec<_>>(),
            [(false, 4), (false, 0), (true, 2), (false, 2), (false, 0)]
        );
        assert_eq!(wifi_field_shapes(&text_report(b"WH")), Some(Vec::new()));
        assert_eq!(wifi_field_shapes(&text_report(b"WC1")), None);
    }

    #[test]
    fn anonymized_decoder_exposes_neither_wifi_values_nor_fabricated_addresses() {
        let mut bytes = text_report(b"2WHtest-alias,test-key,03");
        bytes[4..10].copy_from_slice(&[0, 0xa2, 0, 0, 0, 1]);
        let mut decoder = Decoder::for_recording(true);
        let report = decoder.decode_with_secrets(&bytes);

        assert!(matches!(
            report.event,
            DongleEvent::Text {
                message: TrackerMessage::WifiHostInfo,
                ..
            }
        ));
        assert!(report.wifi_secret.is_none());
        assert!(decoder.tracker_address(2).is_none());
    }
}
