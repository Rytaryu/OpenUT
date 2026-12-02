//! Select a camera rate and read only the Hub's server-side preference records.

use std::io;
use std::path::Path;

use openut_hublog::decode::Decoder;
use openut_hublog::header::{FileKind, ParsedLine, parse_line};
use openut_hublog::tail::{LogSource, parse_log_name};

use crate::source_fs::FsLogSource;

const MAX_FILES: usize = 30;
const READ_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CameraRate {
    Hz50,
    Hz60,
}

impl CameraRate {
    pub const fn from_fps(fps: u8) -> Option<Self> {
        match fps {
            50 => Some(Self::Hz50),
            60 => Some(Self::Hz60),
            _ => None,
        }
    }

    pub const fn fps(self) -> u8 {
        match self {
            Self::Hz50 => 50,
            Self::Hz60 => 60,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Setting,
    Hub,
    Default,
}

pub fn camera_rate(setting: Option<u8>, hub: Option<CameraRate>) -> (CameraRate, Source) {
    if let Some(rate) = setting.and_then(CameraRate::from_fps) {
        (rate, Source::Setting)
    } else if let Some(rate) = hub {
        (rate, Source::Hub)
    } else {
        (CameraRate::Hz60, Source::Default)
    }
}

/// The header parser separates the source function from the record's message.
pub fn latest_line(line: &str) -> Option<CameraRate> {
    let ParsedLine::Entry(entry) = parse_line(line) else {
        return None;
    };
    if !matches!(
        entry.func,
        "OETServer::ParseConfig" | "OETServer::SetCameraFrameRateToAllTrackers"
    ) {
        return None;
    }
    let fps = entry
        .body
        .trim()
        .strip_prefix("Camera frame rate:")?
        .trim()
        .parse()
        .ok()?;
    CameraRate::from_fps(fps)
}

pub fn latest_bytes(bytes: &[u8]) -> Option<CameraRate> {
    let mut decoder = Decoder::new();
    decoder
        .push(bytes)
        .into_iter()
        .chain(decoder.finish())
        .fold(None, |last, line| latest_line(&line).or(last))
}

/// Read the newest server file with a valid rate, scanning at most 30 files.
/// Files are read in bounded chunks through the same adapter as the watcher.
pub fn from_source<S: LogSource>(source: &S) -> Result<Option<CameraRate>, S::Error> {
    let mut files = source
        .list()?
        .into_iter()
        .filter_map(|file| {
            let name = parse_log_name(&file.name)?;
            (name.kind == FileKind::Server).then_some((name, file))
        })
        .collect::<Vec<_>>();
    files.sort_by(|(a, af), (b, bf)| {
        (b.date.year, b.date.month, b.date.day)
            .cmp(&(a.date.year, a.date.month, a.date.day))
            .then_with(|| a.numbered.cmp(&b.numbered))
            .then_with(|| bf.name.cmp(&af.name))
    });
    for (_, file) in files.into_iter().take(MAX_FILES) {
        let mut decoder = Decoder::new();
        let mut last = None;
        let mut offset = 0;
        while offset < file.len {
            let count = (file.len - offset).min(READ_BYTES as u64) as usize;
            let Some(bytes) = source.read_at(&file.name, offset, count)? else {
                break;
            };
            if bytes.is_empty() {
                break;
            }
            offset = offset.saturating_add(bytes.len() as u64);
            for line in decoder.push(&bytes) {
                last = latest_line(&line).or(last);
            }
        }
        for line in decoder.finish() {
            last = latest_line(&line).or(last);
        }
        if last.is_some() {
            return Ok(last);
        }
    }
    Ok(None)
}

pub fn read(root: &Path) -> io::Result<Option<CameraRate>> {
    from_source(&FsLogSource::new(root))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;

    use openut_hublog::tail::LogFile;

    use super::*;

    fn line(function: &str, body: &str) -> String {
        format!("[2026-11-23 12:00:00.000 +9 0x1 INFO {function}] [1] {body}\n")
    }

    fn encoded(text: &str) -> Vec<u8> {
        [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    }

    #[test]
    fn selection_prefers_a_valid_explicit_setting_then_hub_then_sixty() {
        for (setting, hub, expected) in [
            (
                Some(50),
                Some(CameraRate::Hz60),
                (CameraRate::Hz50, Source::Setting),
            ),
            (
                Some(60),
                Some(CameraRate::Hz50),
                (CameraRate::Hz60, Source::Setting),
            ),
            (
                None,
                Some(CameraRate::Hz50),
                (CameraRate::Hz50, Source::Hub),
            ),
            (
                Some(55),
                Some(CameraRate::Hz50),
                (CameraRate::Hz50, Source::Hub),
            ),
            (None, None, (CameraRate::Hz60, Source::Default)),
            (Some(55), None, (CameraRate::Hz60, Source::Default)),
        ] {
            assert_eq!(camera_rate(setting, hub), expected);
        }
    }

    #[test]
    fn only_the_two_server_functions_and_fifty_or_sixty_are_preferences() {
        for function in [
            "OETServer::ParseConfig",
            "OETServer::SetCameraFrameRateToAllTrackers",
        ] {
            for (value, expected) in [
                ("50", Some(CameraRate::Hz50)),
                ("60", Some(CameraRate::Hz60)),
                ("55", None),
                ("500", None),
                ("50 trailing", None),
            ] {
                assert_eq!(
                    latest_line(&line(function, &format!("Camera frame rate: {value}"))),
                    expected
                );
            }
        }
        for (function, body) in [
            (
                "TrackerOnDongle::SetCameraFrameRate",
                "Camera frame rate: 50",
            ),
            ("OETServer::ParseConfig", "Set Camera frame rate: 50"),
            ("Other", "Camera frame rate: 50"),
        ] {
            assert_eq!(latest_line(&line(function, body)), None);
        }
        assert_eq!(latest_line("Camera frame rate: 50"), None);
        assert_eq!(latest_line("# Camera frame rate: 50"), None);
    }

    #[test]
    fn decoding_preserves_the_last_valid_preference_and_an_unterminated_record() {
        let first = line("OETServer::ParseConfig", "Camera frame rate: 60");
        let last = line(
            "OETServer::SetCameraFrameRateToAllTrackers",
            "Camera frame rate: 50",
        );
        let invalid = line("OETServer::ParseConfig", "Camera frame rate: 55");
        assert_eq!(
            latest_bytes(&encoded(&format!("{first}{last}{invalid}"))),
            Some(CameraRate::Hz50)
        );
        assert_eq!(
            latest_bytes(&encoded(last.trim_end())),
            Some(CameraRate::Hz50)
        );
        assert_eq!(latest_bytes(last.as_bytes()), Some(CameraRate::Hz50));
    }

    #[test]
    fn november_23_server_replay_ends_at_fifty_after_the_earlier_sixty_setting() {
        let bytes =
            include_bytes!("../tests/replay/hub-2026-11-23-28/ViveTrackerServer_20261123.txt");
        assert_eq!(latest_bytes(bytes), Some(CameraRate::Hz50));
    }

    #[derive(Default)]
    struct FakeSource {
        files: BTreeMap<String, Vec<u8>>,
        reads: Cell<usize>,
    }

    impl LogSource for FakeSource {
        type Error = std::convert::Infallible;

        fn list(&self) -> Result<Vec<LogFile>, Self::Error> {
            Ok(self
                .files
                .iter()
                .map(|(name, bytes)| LogFile {
                    name: name.clone(),
                    len: bytes.len() as u64,
                })
                .collect())
        }

        fn read_at(
            &self,
            name: &str,
            offset: u64,
            max: usize,
        ) -> Result<Option<Vec<u8>>, Self::Error> {
            self.reads.set(self.reads.get() + 1);
            Ok(self
                .files
                .get(name)
                .map(|bytes| bytes[offset as usize..].iter().take(max).copied().collect()))
        }
    }

    #[test]
    fn newest_server_file_wins_and_missing_preferences_fall_back_to_the_previous_day() {
        let mut source = FakeSource::default();
        source.files.insert(
            "ViveTrackerServer_20261122.txt".to_owned(),
            encoded(&line("OETServer::ParseConfig", "Camera frame rate: 60")),
        );
        source.files.insert(
            "ViveTrackerServer_20261123.txt".to_owned(),
            encoded(&line("OETServer::ParseConfig", "Camera frame rate: 50")),
        );
        source.files.insert(
            "ViveTrackerServer_20261124.txt".to_owned(),
            encoded(&line("Other", "Camera frame rate: 60")),
        );
        source.files.insert(
            "ViveTrackerDriver_20261125.txt".to_owned(),
            encoded(&line("OETServer::ParseConfig", "Camera frame rate: 60")),
        );
        assert_eq!(from_source(&source), Ok(Some(CameraRate::Hz50)));
        assert_eq!(source.reads.get(), 2);
        source.files.insert(
            "ViveTrackerServer_20261124.txt".to_owned(),
            encoded(&line("OETServer::ParseConfig", "Camera frame rate: 60")),
        );
        assert_eq!(from_source(&source), Ok(Some(CameraRate::Hz60)));
    }

    #[test]
    fn scan_uses_no_more_than_thirty_server_files() {
        let mut source = FakeSource::default();
        source.files.insert(
            "ViveTrackerServer_20261031.txt".to_owned(),
            encoded(&line("OETServer::ParseConfig", "Camera frame rate: 50")),
        );
        for day in 1..=30 {
            source.files.insert(
                format!("ViveTrackerServer_202611{day:02}.txt"),
                encoded("# no preference\n"),
            );
        }
        assert_eq!(from_source(&source), Ok(None));
        assert_eq!(source.reads.get(), 30);
    }

    #[test]
    fn filesystem_read_does_not_persist_an_inherited_hub_preference() -> io::Result<()> {
        let directory = crate::paths::TestDirectory::new()?;
        std::fs::write(
            directory.0.join("ViveTrackerServer_20261123.txt"),
            encoded(&line("OETServer::ParseConfig", "Camera frame rate: 50")),
        )?;
        assert_eq!(read(&directory.0)?, Some(CameraRate::Hz50));
        assert!(!directory.0.join("config.toml").exists());
        Ok(())
    }
}
