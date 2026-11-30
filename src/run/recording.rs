//! Writes the private M2 recording of a run's input stream.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter};
use std::path::Path;

use openut_core::time::{LogTime, UtcOffset};
use openut_dongle::decode::{Decoder, DongleEvent};
use openut_dongle::record::{
    Device, EndReason, Header, Mode, Note, RawReport, Record, RecordWriter,
};
use openut_dongle::run::Stamp;

const MAX_DURATION_US: u64 = 60 * 60 * 1_000_000;
const TICK_US: u64 = 1_000_000;

pub(super) const PRIVATE_RECORDING_NOTICE: &str =
    "記録には個人の情報が入りうるので、人に渡すときは export --anonymize を使ってください。";
pub(super) const RECORDING_LIMIT_NOTICE: &str =
    "60 分に達したため記録を終了しました。OpenUT は動作を続けます。";

pub(super) struct Recording {
    writer: RecordWriter<BufWriter<File>>,
    decoder: Decoder,
    destination: String,
    start_us: u64,
    last_us: u64,
    last_tick_us: u64,
    reports: u64,
    malformed: u64,
    time_reversed: u64,
    dropped_reports: Option<u64>,
}

impl Recording {
    pub(super) fn open(
        local_app_data: &Path,
        start: Stamp,
        device: Device,
        hub_running: bool,
    ) -> io::Result<Self> {
        if local_app_data.as_os_str().is_empty() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let directory = local_app_data.join("OpenUT").join("dongle");
        fs::create_dir_all(&directory).map_err(sanitized)?;
        let (date, time) = LogTime(start.wall_ms).to_local(UtcOffset(0));
        let base = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}-record",
            date.year, date.month, date.day, time.hour, time.minute, time.second,
        );
        let (name, file) = create_recording(&directory, &base)?;
        let header = Header {
            tool: format!("openut {}", env!("CARGO_PKG_VERSION")),
            mode: Mode::Record,
            started_wall_ms: start.wall_ms,
            device,
            server_running_at_start: hub_running,
            anonymized: false,
        };
        let mut writer = RecordWriter::new(BufWriter::new(file), &header).map_err(sanitized)?;
        writer.flush().map_err(sanitized)?;

        Ok(Self {
            writer,
            decoder: Decoder::default(),
            destination: format!("%LOCALAPPDATA%\\OpenUT\\dongle\\{name}"),
            start_us: start.mono_us,
            last_us: 0,
            last_tick_us: 0,
            reports: 0,
            malformed: 0,
            time_reversed: 0,
            dropped_reports: None,
        })
    }

    pub(super) fn destination(&self) -> &str {
        &self.destination
    }

    pub(super) fn expired(&self, now: Stamp) -> bool {
        now.mono_us >= self.deadline_us()
    }

    pub(super) fn deadline_us(&self) -> u64 {
        self.start_us.saturating_add(MAX_DURATION_US)
    }

    pub(super) fn set_dropped_reports(&mut self, count: u64) {
        self.dropped_reports = Some(count);
    }

    pub(super) fn report(&mut self, raw: &RawReport) -> io::Result<()> {
        let at = Stamp {
            mono_us: raw.mono_us,
            wall_ms: raw.wall_ms,
        };
        if self.expired(at) {
            return Ok(());
        }
        let elapsed_us = self.elapsed_us(raw.mono_us);
        let mono_us = self.last_us.max(elapsed_us);
        let reversed = raw.mono_us < self.start_us || elapsed_us < self.last_us;
        let malformed = matches!(
            self.decoder.decode(&raw.bytes),
            DongleEvent::Malformed { .. }
        );
        self.write(&Record::Input(RawReport {
            mono_us,
            ..raw.clone()
        }))?;
        self.last_us = mono_us;
        self.reports = self.reports.saturating_add(1);
        self.time_reversed = self.time_reversed.saturating_add(u64::from(reversed));
        self.malformed = self.malformed.saturating_add(u64::from(malformed));
        self.tick(at)
    }

    pub(super) fn tick(&mut self, now: Stamp) -> io::Result<()> {
        if self.expired(now) {
            return Ok(());
        }
        let mono_us = self.elapsed_us(now.mono_us).max(self.last_us);
        if mono_us - self.last_tick_us < TICK_US {
            return Ok(());
        }
        self.write(&Record::Tick {
            mono_us,
            wall_ms: now.wall_ms,
        })?;
        self.writer.flush().map_err(sanitized)?;
        self.last_us = mono_us;
        self.last_tick_us = mono_us;
        Ok(())
    }

    pub(super) fn finish(mut self, now: Stamp, reason: EndReason) -> io::Result<String> {
        let elapsed_us = self.elapsed_us(now.mono_us);
        let mono_us = elapsed_us.clamp(self.last_us, MAX_DURATION_US);
        let beyond_cap_ms =
            i64::try_from(elapsed_us.saturating_sub(mono_us) / 1_000).unwrap_or(i64::MAX);
        let wall_ms = now.wall_ms.saturating_sub(beyond_cap_ms);
        if reason == EndReason::Duration {
            self.write(&Record::Note {
                mono_us,
                wall_ms,
                text: Note::Duration,
            })?;
        }
        self.write(&Record::Footer {
            mono_us,
            wall_ms: Some(wall_ms),
            reports: self.reports,
            malformed: self.malformed,
            estimated_lost: None,
            dropped_reports: self.dropped_reports,
            reason,
            time_reversed: self.time_reversed,
        })?;
        self.writer.flush().map_err(sanitized)?;
        Ok(self.destination)
    }

    fn elapsed_us(&self, at_us: u64) -> u64 {
        at_us.saturating_sub(self.start_us)
    }

    fn write(&mut self, record: &Record) -> io::Result<()> {
        self.writer.write_record(record).map_err(sanitized)
    }
}

fn create_recording(directory: &Path, base: &str) -> io::Result<(String, File)> {
    let mut index = 1_u64;
    loop {
        let name = if index == 1 {
            format!("{base}.jsonl")
        } else {
            format!("{base}-{index}.jsonl")
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(&name))
        {
            Ok(file) => return Ok((name, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                index = index.checked_add(1).ok_or(io::ErrorKind::AlreadyExists)?;
            }
            Err(error) => return Err(sanitized(error)),
        }
    }
}

fn sanitized(error: io::Error) -> io::Error {
    io::Error::from(error.kind())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use openut_dongle::anonymize::anonymize_recording;
    use openut_dongle::record::{RecordReader, TrackerLabel};
    use openut_dongle::replay::Replay;
    use openut_dongle::summary::write_summary;

    use super::*;
    use crate::paths::TestDirectory;

    const DEVICE: Device = Device {
        vid: 0x0bb4,
        pid: 0x0350,
        interface: 0,
        usage_page: 0xff00,
        usage: 1,
    };
    const START: Stamp = Stamp {
        mono_us: 1900,
        wall_ms: 1_000,
    };
    const SERIAL: &str = "synthetic-serial-private";
    const WIFI_NAME: &str = "synthetic-network";
    const WIFI_PASSWORD: &str = "synthetic-password";
    const ADDRESS: [u8; 6] = [0, 0xf2, 0xed, 0xec, 0xeb, 1];

    fn stamp(at_us: u64) -> Stamp {
        Stamp {
            mono_us: START.mono_us + at_us,
            wall_ms: START.wall_ms + i64::try_from(at_us / 1_000).unwrap(),
        }
    }

    fn text(at_us: u64, message: &str) -> RawReport {
        let mut bytes = vec![0x28, 0x34, 0x12];
        bytes.extend(ADDRESS);
        bytes.extend([1, 1, u8::try_from(message.len()).unwrap()]);
        bytes.extend_from_slice(message.as_bytes());
        let at = stamp(at_us);
        RawReport {
            mono_us: at.mono_us,
            wall_ms: at.wall_ms,
            bytes,
        }
    }

    fn contents(directory: &Path, destination: &str) -> Vec<u8> {
        let filename = destination.rsplit('\\').next().unwrap();
        fs::read(directory.join("OpenUT").join("dongle").join(filename)).unwrap()
    }

    #[test]
    fn selects_a_new_name_for_a_second_recording_in_the_same_second() {
        let directory = TestDirectory::new().unwrap();
        let mut first = Recording::open(&directory.0, START, DEVICE, true).unwrap();
        let second = Recording::open(&directory.0, START, DEVICE, false).unwrap();
        assert_eq!(
            first.destination(),
            "%LOCALAPPDATA%\\OpenUT\\dongle\\19700101-000001-record.jsonl"
        );
        assert_eq!(
            second.destination(),
            "%LOCALAPPDATA%\\OpenUT\\dongle\\19700101-000001-record-2.jsonl"
        );

        first.report(&text(10, "NAZZ")).unwrap();
        let first = first.finish(stamp(20), EndReason::Complete).unwrap();
        let second = second.finish(stamp(30), EndReason::Complete).unwrap();
        let first = contents(&directory.0, &first);
        let second = contents(&directory.0, &second);
        let mut first = RecordReader::new(Cursor::new(first)).unwrap();
        let mut second = RecordReader::new(Cursor::new(second)).unwrap();
        assert!(first.header().server_running_at_start);
        assert!(!second.header().server_running_at_start);
        assert!(matches!(
            first.read_record().unwrap(),
            Some(Record::Input(_))
        ));
        assert!(matches!(
            second.read_record().unwrap(),
            Some(Record::Footer { reports: 0, .. })
        ));
        assert_eq!(second.read_record().unwrap(), None);
    }

    #[test]
    fn writes_private_reports_and_ticks_to_eof_and_can_export_them() {
        let directory = TestDirectory::new().unwrap();
        let mut recording = Recording::open(&directory.0, START, DEVICE, false).unwrap();
        let inputs = [
            text(10, &format!("NADS{SERIAL}")),
            text(20, &format!("WH{WIFI_NAME},{WIFI_PASSWORD},05")),
        ];
        for input in &inputs {
            recording.report(input).unwrap();
        }
        recording.tick(stamp(TICK_US)).unwrap();
        recording.set_dropped_reports(7);
        let destination = recording
            .finish(stamp(TICK_US + 10), EndReason::Complete)
            .unwrap();
        assert!(PRIVATE_RECORDING_NOTICE.contains("export --anonymize"));
        let raw = contents(&directory.0, &destination);
        let mut reader = RecordReader::new(Cursor::new(&raw)).unwrap();
        assert_eq!(reader.header().device, DEVICE);
        assert!(!reader.header().anonymized);
        for input in inputs {
            assert_eq!(
                reader.read_record().unwrap(),
                Some(Record::Input(RawReport {
                    mono_us: input.mono_us - START.mono_us,
                    ..input
                }))
            );
        }
        assert!(matches!(
            reader.read_record().unwrap(),
            Some(Record::Tick {
                mono_us: TICK_US,
                ..
            })
        ));
        assert!(matches!(
            reader.read_record().unwrap(),
            Some(Record::Footer {
                reports: 2,
                malformed: 0,
                reason: EndReason::Complete,
                dropped_reports: Some(7),
                ..
            })
        ));
        assert_eq!(reader.read_record().unwrap(), None);

        let mut summary = Vec::new();
        write_summary(Cursor::new(&raw), &mut summary, None).unwrap();
        let exported = anonymize_recording(Cursor::new(&raw), None).unwrap();
        let mut export = RecordReader::new(Cursor::new(exported.as_bytes())).unwrap();
        assert!(export.header().anonymized);
        let mut last = None;
        while let Some(row) = export.read_record().unwrap() {
            if let Record::Input(report) = &row {
                assert!(
                    !report
                        .bytes
                        .windows(ADDRESS.len())
                        .any(|part| part == ADDRESS)
                );
                for value in [SERIAL, WIFI_NAME, WIFI_PASSWORD] {
                    assert!(
                        !report
                            .bytes
                            .windows(value.len())
                            .any(|part| part == value.as_bytes())
                    );
                }
            }
            last = Some(row);
        }
        assert!(matches!(
            last,
            Some(Record::Footer {
                reason: EndReason::Complete,
                dropped_reports: Some(7),
                ..
            })
        ));
        let summary = std::str::from_utf8(&summary).unwrap();
        assert!(summary.contains("WH 3 欄"));
        assert!(summary.contains("読み取りの破棄: 7 件"));
        let mut shared_summary = Vec::new();
        write_summary(Cursor::new(exported.as_bytes()), &mut shared_summary, None).unwrap();
        assert!(
            std::str::from_utf8(&shared_summary)
                .unwrap()
                .contains("読み取りの破棄: 7 件")
        );
        for value in [
            SERIAL,
            WIFI_NAME,
            WIFI_PASSWORD,
            "f2edeceb01",
            "f2:ed:ec:eb:01",
        ] {
            assert!(!summary.contains(value));
        }
    }

    #[test]
    fn replays_wrapping_pose_sequences_by_endpoint_before_and_after_export() {
        let directory = TestDirectory::new().unwrap();
        let mut recording = Recording::open(&directory.0, START, DEVICE, false).unwrap();
        let mut expected = Vec::new();
        let mut elapsed_us = 0;
        for sequence in [254, 255, 0, 1] {
            for (label, endpoint) in [('A', 1), ('B', 2)] {
                elapsed_us += 4_000;
                // Two synthetic endpoints share the same slot hint.
                let mut address = ADDRESS;
                address[5] = endpoint;
                let mut payload = [0; 37];
                payload[0] = sequence;
                payload[14..16].copy_from_slice(&0x3c00_u16.to_le_bytes());
                payload[36] = 2;
                let mut bytes = vec![0x28, 0x34, 0x12];
                bytes.extend(address);
                bytes.extend([0x10, 0x01, 37]);
                bytes.extend(payload);
                let at = stamp(elapsed_us);
                recording
                    .report(&RawReport {
                        mono_us: at.mono_us,
                        wall_ms: at.wall_ms,
                        bytes,
                    })
                    .unwrap();
                expected.push((elapsed_us, TrackerLabel(label), sequence));
            }
        }
        let destination = recording
            .finish(stamp(elapsed_us + 1), EndReason::Complete)
            .unwrap();
        let raw = contents(&directory.0, &destination);
        let exported = anonymize_recording(Cursor::new(&raw), None).unwrap();

        for input in [raw.as_slice(), exported.as_bytes()] {
            let mut replay = Replay::new(Cursor::new(input)).unwrap();
            let mut poses = Vec::new();
            while let Some(step) = replay.read_step().unwrap() {
                if let Some(DongleEvent::Pose { tracker, sample }) = step.event {
                    poses.push((step.mono_us, tracker, sample.sequence));
                }
            }
            assert_eq!(poses, expected);
            let stats = replay.stats();
            assert_eq!(stats.malformed_reports, 0);
            assert_eq!(stats.omitted_reports, 0);
        }
    }

    #[test]
    fn stops_recording_at_the_limit_even_when_finalized_late() {
        let directory = TestDirectory::new().unwrap();
        let mut recording = Recording::open(&directory.0, START, DEVICE, false).unwrap();
        assert!(!recording.expired(stamp(MAX_DURATION_US - 1)));
        assert!(recording.expired(stamp(MAX_DURATION_US)));
        recording.report(&text(MAX_DURATION_US, "NAZZ")).unwrap();
        recording.tick(stamp(MAX_DURATION_US)).unwrap();
        recording.set_dropped_reports(0);
        let destination = recording
            .finish(stamp(MAX_DURATION_US + 123_000), EndReason::Duration)
            .unwrap();
        assert!(RECORDING_LIMIT_NOTICE.contains("OpenUT は動作を続けます"));
        let raw = contents(&directory.0, &destination);
        let mut reader = RecordReader::new(Cursor::new(raw)).unwrap();
        assert_eq!(
            reader.read_record().unwrap(),
            Some(Record::Note {
                mono_us: MAX_DURATION_US,
                wall_ms: stamp(MAX_DURATION_US).wall_ms,
                text: Note::Duration,
            })
        );
        assert_eq!(
            reader.read_record().unwrap(),
            Some(Record::Footer {
                mono_us: MAX_DURATION_US,
                wall_ms: Some(stamp(MAX_DURATION_US).wall_ms),
                reports: 0,
                malformed: 0,
                estimated_lost: None,
                dropped_reports: Some(0),
                reason: EndReason::Duration,
                time_reversed: 0,
            })
        );
        assert_eq!(reader.read_record().unwrap(), None);
    }

    #[test]
    fn burst_overflow_is_counted_in_the_recording_footer() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;

        use openut_dongle::run::{Clock, ReadOutcome, ReportSource};

        use super::super::capture::{CaptureItem, capture};

        const SENT: u64 = 128;

        struct Burst {
            left: u64,
            bytes: Vec<u8>,
            finished: mpsc::Sender<()>,
        }

        impl ReportSource for Burst {
            fn read_timeout(&mut self, _: Duration) -> ReadOutcome {
                if self.left == 0 {
                    self.finished.send(()).unwrap();
                    return ReadOutcome::Removed;
                }
                self.left -= 1;
                ReadOutcome::Report(self.bytes.clone())
            }
        }

        struct FixedClock;

        impl Clock for FixedClock {
            fn now(&mut self) -> Stamp {
                START
            }
        }

        let directory = TestDirectory::new().unwrap();
        let mut recording = Recording::open(&directory.0, START, DEVICE, false).unwrap();
        let deadline = recording.deadline_us();
        let (finished, wait_for_burst) = mpsc::channel();
        let overflow = AtomicU64::new(0);
        let result = capture(
            Burst {
                left: SENT,
                bytes: text(0, "NAZZ").bytes,
                finished,
            },
            FixedClock,
            &AtomicBool::new(false),
            |at| {
                if at.mono_us < deadline {
                    overflow.fetch_add(1, Ordering::Relaxed);
                }
            },
            |stream, _| {
                // Let the reader complete the burst before draining the bounded queue.
                wait_for_burst.recv_timeout(Duration::from_secs(5)).unwrap();
                for item in stream {
                    let CaptureItem::Report(report) = item else {
                        panic!("the burst should only deliver reports");
                    };
                    recording.report(&report).unwrap();
                }
                Ok(())
            },
        );
        assert!(result.is_err());
        let dropped = overflow.load(Ordering::Relaxed);
        assert!(dropped > 0);
        recording.set_dropped_reports(dropped);
        let destination = recording
            .finish(stamp(1), EndReason::DeviceRemoved)
            .unwrap();

        let raw = contents(&directory.0, &destination);
        let mut reader = RecordReader::new(Cursor::new(raw)).unwrap();
        let mut persisted = 0;
        let footer = loop {
            match reader.read_record().unwrap() {
                Some(Record::Input(_)) => persisted += 1,
                footer => break footer,
            }
        };
        assert_eq!(persisted + dropped, SENT);
        assert!(matches!(
            footer,
            Some(Record::Footer {
                dropped_reports: Some(count),
                reports,
                ..
            }) if count == dropped && reports == persisted
        ));
        assert_eq!(reader.read_record().unwrap(), None);
    }

    #[test]
    fn stopping_persists_received_reports_and_ticks_before_the_footer() {
        use std::collections::VecDeque;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;

        use openut_dongle::run::{Clock, ReadOutcome, ReportSource};

        use super::super::capture::{CaptureItem, capture, drain_after_stop};

        const TIMEOUT: Duration = Duration::from_secs(5);
        const FIRST: u64 = 10_000;
        const SECOND: u64 = 400_000;
        const TICK: u64 = 1_100_000;
        const THIRD: u64 = 1_300_000;
        const AFTER_STOP: u64 = 1_400_000;

        struct Burst {
            input: VecDeque<ReadOutcome>,
            buffered: mpsc::SyncSender<()>,
            release: mpsc::Receiver<()>,
        }

        impl ReportSource for Burst {
            fn read_timeout(&mut self, _: Duration) -> ReadOutcome {
                if let Some(read) = self.input.pop_front() {
                    return read;
                }
                self.buffered.send(()).unwrap();
                self.release.recv_timeout(TIMEOUT).unwrap();
                ReadOutcome::Report(text(AFTER_STOP, "NAZZ").bytes)
            }
        }

        struct ScriptClock(std::array::IntoIter<Stamp, 5>);

        impl Clock for ScriptClock {
            fn now(&mut self) -> Stamp {
                self.0.next().expect("one stamp for each synthetic read")
            }
        }

        for has_pending in [false, true] {
            let directory = TestDirectory::new().unwrap();
            let mut recording = Recording::open(&directory.0, START, DEVICE, false).unwrap();
            let (buffered, wait_for_burst) = mpsc::sync_channel(0);
            let (release, released) = mpsc::channel();
            let mut release = Some(release);
            let stop = AtomicBool::new(false);
            let source = Burst {
                input: VecDeque::from([
                    ReadOutcome::Report(text(FIRST, "NAZZ").bytes),
                    ReadOutcome::Report(text(SECOND, "NAZZ").bytes),
                    ReadOutcome::Idle,
                    ReadOutcome::Report(text(THIRD, "NAZZ").bytes),
                ]),
                buffered,
                release: released,
            };
            let clock = ScriptClock(
                [FIRST, SECOND, TICK, THIRD, AFTER_STOP]
                    .map(stamp)
                    .into_iter(),
            );
            capture(
                source,
                clock,
                &stop,
                |_| panic!("the synthetic queue never fills"),
                |stream, dropped| {
                    wait_for_burst.recv_timeout(TIMEOUT).unwrap();
                    let CaptureItem::Report(first) = stream.try_recv().unwrap() else {
                        panic!("the first captured item should be a report");
                    };
                    recording.report(&first).unwrap();
                    let pending = has_pending.then(|| stream.try_recv().unwrap());

                    drain_after_stop(&stop, &stream, pending, |item| {
                        assert!(stop.load(Ordering::Relaxed));
                        if let Some(release) = release.take() {
                            release.send(()).unwrap();
                        }
                        match item {
                            CaptureItem::Report(report) => recording.report(report),
                            CaptureItem::Idle(at) => recording.tick(*at),
                        }
                        .map_err(|error| error.to_string())
                    })?;
                    recording.set_dropped_reports(dropped.load(Ordering::Relaxed));
                    Ok(())
                },
            )
            .unwrap();

            let destination = recording
                .finish(stamp(AFTER_STOP), EndReason::Complete)
                .unwrap();
            let raw = contents(&directory.0, &destination);
            let mut reader = RecordReader::new(Cursor::new(raw)).unwrap();
            let recorded_report = |mono_us| {
                Record::Input(RawReport {
                    mono_us,
                    ..text(mono_us, "NAZZ")
                })
            };
            for expected in [
                recorded_report(FIRST),
                recorded_report(SECOND),
                Record::Tick {
                    mono_us: TICK,
                    wall_ms: stamp(TICK).wall_ms,
                },
                recorded_report(THIRD),
                Record::Footer {
                    mono_us: AFTER_STOP,
                    wall_ms: Some(stamp(AFTER_STOP).wall_ms),
                    reports: 3,
                    malformed: 0,
                    estimated_lost: None,
                    dropped_reports: Some(0),
                    reason: EndReason::Complete,
                    time_reversed: 0,
                },
            ] {
                assert_eq!(reader.read_record().unwrap(), Some(expected));
            }
            assert_eq!(reader.read_record().unwrap(), None);
        }
    }

    #[test]
    fn recording_errors_do_not_include_a_private_path_or_payload() {
        let error = sanitized(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "synthetic-private-profile-path",
        ));
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.get_ref().is_none());
    }
}
