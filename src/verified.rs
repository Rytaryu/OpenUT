//! Firmware compatibility notices backed by the release's reviewed allowlist.

use std::collections::BTreeSet;
use std::fmt;

use serde::Deserialize;

/// The firmware versions recorded by the PM for this release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    firmware: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedError;

impl fmt::Display for VerifiedError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("invalid verified firmware list")
    }
}

impl std::error::Error for VerifiedError {}

impl Verified {
    /// Reads only `firmware`; `[tested]` is used by the release notes instead.
    pub fn parse(source: &str) -> Result<Self, VerifiedError> {
        #[derive(Deserialize)]
        struct List {
            firmware: Vec<String>,
        }
        let values: List = toml::from_str(source).map_err(|_| VerifiedError)?;
        let mut firmware = BTreeSet::new();
        for value in values.firmware {
            let value = value.trim();
            if value.is_empty() || value.chars().any(char::is_control) {
                return Err(VerifiedError);
            }
            firmware.insert(value.to_owned());
        }
        Ok(Self { firmware })
    }

    pub fn embedded() -> Result<Self, VerifiedError> {
        Self::parse(include_str!("../release/verified.toml"))
    }

    pub fn firmware(&self) -> impl Iterator<Item = &str> {
        self.firmware.iter().map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.firmware.is_empty()
    }

    pub fn contains(&self, value: &str) -> bool {
        self.firmware.contains(value.trim())
    }
}

/// One value's informational notice. It does not identify or disable a tracker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareNotice {
    pub version: String,
}

impl FirmwareNotice {
    pub fn message(&self) -> String {
        format!(
            "ファームウェア{}は、このバージョンのOpenUTで確かめていません",
            self.version
        )
    }
}

/// An instance is owned by one application run, including an automatic start.
#[derive(Debug)]
pub struct FirmwareNotices {
    verified: Verified,
    notified: BTreeSet<String>,
}

impl FirmwareNotices {
    pub fn new(verified: Verified) -> Self {
        Self {
            verified,
            notified: BTreeSet::new(),
        }
    }

    /// NAV1 is meaningful before the tracker has supplied its serial identity.
    pub fn observe_nav1_report(
        &mut self,
        report: &openut_dongle::record::RawReport,
    ) -> Option<FirmwareNotice> {
        use openut_dongle::decode::{Decoder, DeviceInfoField, DongleEvent, TrackerMessage};
        // Pose reports dominate the stream; only a NAV1 candidate needs decoding.
        if self.verified.is_empty() || !report.bytes.windows(4).any(|word| word == b"NAV1") {
            return None;
        }
        let DongleEvent::Text {
            message:
                TrackerMessage::DeviceInfo {
                    field: DeviceInfoField::Nav1,
                    value,
                },
            ..
        } = Decoder::default().decode(&report.bytes)
        else {
            return None;
        };
        let version = value.expose().trim();
        if version.len() > 32
            || !version.bytes().any(|byte| byte.is_ascii_digit())
            || !version
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            return None;
        }
        self.observe(version)
    }

    /// Consumes firmware associated with an accepted NAV1 identity event only.
    pub fn observe_events(&mut self, events: &[openut_runtime::Output]) -> Vec<FirmwareNotice> {
        events
            .iter()
            .filter_map(|event| {
                let openut_runtime::Output::Event(openut_core::event::Event::SerialKnown {
                    firmware: Some(version),
                    ..
                }) = event
                else {
                    return None;
                };
                // The NAV1 adapter accepts this documented numeric dotted form. Do
                // not let a synthetic or restored event expose arbitrary free text.
                let version = version.trim();
                if version.len() > 32
                    || !version.bytes().any(|byte| byte.is_ascii_digit())
                    || !version
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b'.')
                {
                    return None;
                }
                self.observe(version)
            })
            .collect()
    }

    pub fn observe(&mut self, received: &str) -> Option<FirmwareNotice> {
        let version = received.trim();
        if self.verified.is_empty()
            || self.verified.contains(version)
            || version.is_empty()
            || version.chars().any(char::is_control)
            || !self.notified.insert(version.to_owned())
        {
            return None;
        }
        Some(FirmwareNotice {
            version: version.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{FirmwareNotices, Verified};

    #[test]
    fn the_embedded_reviewed_file_is_readable() {
        assert!(Verified::embedded().is_ok());
    }

    #[test]
    fn an_empty_list_does_not_notify_before_the_pm_records_hardware_checks() {
        let mut notices = FirmwareNotices::new(Verified::parse("firmware = []").unwrap());
        assert_eq!(notices.observe("synthetic-version"), None);
    }

    #[test]
    fn compared_versions_and_notice_keys_ignore_surrounding_whitespace() {
        let verified = Verified::parse("firmware = [' checked-version  ']").unwrap();
        assert!(verified.contains("\tchecked-version\n"));
        let mut notices = FirmwareNotices::new(verified);
        assert_eq!(notices.observe(" checked-version "), None);
        let notice = notices.observe(" new-version ").unwrap();
        assert_eq!(notice.version, "new-version");
        assert_eq!(
            notice.message(),
            "ファームウェアnew-versionは、このバージョンのOpenUTで確かめていません"
        );
        assert_eq!(notices.observe("new-version"), None);
        assert_eq!(notices.observe("\tnew-version\n"), None);
    }

    #[test]
    fn malformed_reviewed_lists_are_rejected_without_echoing_values() {
        for source in [
            "",
            "firmware = true",
            "firmware = [1]",
            "firmware = ['']",
            "[",
        ] {
            assert!(Verified::parse(source).is_err(), "source: {source:?}");
        }
        assert!(Verified::parse("firmware = ['checked']\n[tested]\nheadset = 'example'").is_ok());
    }

    #[test]
    fn chronological_firmware_replay_notifies_once_per_unchecked_value_per_run() {
        let verified = Verified::parse("firmware = ['checked']").unwrap();
        let mut notices = FirmwareNotices::new(verified.clone());
        let events = [
            (0, "checked"),
            (10, " unchecked-a "),
            (20, "unchecked-a"),
            (30, "checked"),
            (40, "unchecked-b"),
            (50, "unchecked-b "),
        ];
        let actual: Vec<_> = events
            .into_iter()
            .filter_map(|(at, value)| notices.observe(value).map(|notice| (at, notice.version)))
            .collect();
        assert_eq!(
            actual,
            [
                (10, "unchecked-a".to_owned()),
                (40, "unchecked-b".to_owned())
            ]
        );
        assert!(
            FirmwareNotices::new(verified)
                .observe("unchecked-a")
                .is_some()
        );
    }

    #[test]
    fn nav1_notifies_before_any_serial_or_connection_record() {
        let report = |payload: &[u8]| {
            let mut bytes = vec![
                0x28,
                0,
                0,
                0,
                0xa0,
                0,
                0,
                0,
                1,
                1,
                1,
                u8::try_from(payload.len()).unwrap(),
            ];
            bytes.extend_from_slice(payload);
            openut_dongle::record::RawReport {
                mono_us: 0,
                wall_ms: 0,
                bytes,
            }
        };
        let mut notices = FirmwareNotices::new(Verified::parse("firmware = ['1.0']").unwrap());
        assert_eq!(notices.observe_nav1_report(&report(b"NAV11.0")), None);
        assert_eq!(
            notices
                .observe_nav1_report(&report(b"NAV12.0"))
                .unwrap()
                .version,
            "2.0"
        );
        assert_eq!(notices.observe_nav1_report(&report(b"NAV12.0")), None);
        assert_eq!(
            notices.observe_nav1_report(&report(b"NAV1synthetic-private-value")),
            None
        );
        assert_eq!(
            notices.observe_nav1_report(&report(b"NADSsynthetic-private-serial")),
            None
        );
    }

    #[test]
    fn accepted_firmware_events_notify_once_without_exposing_other_identity_fields() {
        use openut_core::event::Event;
        use openut_core::tracker::{Serial, TrackerKey};
        use openut_runtime::Output;
        let mut notices = FirmwareNotices::new(Verified::parse("firmware = ['1.0']").unwrap());
        let event = |value: &str| {
            Output::Event(Event::SerialKnown {
                tracker: TrackerKey(1),
                serial: Serial("synthetic-private-identity".to_owned()),
                hub_number: None,
                firmware: Some(value.to_owned()),
            })
        };
        let actual = notices.observe_events(&[
            event("1.0"),
            event("2.0"),
            event("2.0"),
            event("synthetic-private-name"),
            event("3.0"),
        ]);
        assert_eq!(
            actual
                .iter()
                .map(|notice| notice.version.as_str())
                .collect::<Vec<_>>(),
            ["2.0", "3.0"]
        );
        assert!(
            actual
                .iter()
                .all(|notice| !notice.message().contains("private"))
        );
        assert!(notices.observe_events(&[event("2.0")]).is_empty());
    }

    #[test]
    fn unusable_reports_do_not_put_control_characters_into_notices() {
        let mut notices = FirmwareNotices::new(Verified::parse("firmware = ['checked']").unwrap());
        assert_eq!(notices.observe(" "), None);
        assert_eq!(notices.observe("unchecked\nsecond-line"), None);
    }
}
