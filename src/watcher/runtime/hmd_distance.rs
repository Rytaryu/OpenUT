//! The watcher's opt-in, local-only daily distance log.

use std::path::PathBuf;
use std::time::Duration;

use openut_core::time::LogTime;

use crate::hmd_distance::TrackerDistance;
#[cfg(windows)]
use crate::steamvr::client::Client;

use super::AppLog;

pub(super) struct HmdDistanceLog {
    log: Option<AppLog>,
    origin: LogTime,
}

impl HmdDistanceLog {
    pub(super) fn new(enabled: bool, root: Option<PathBuf>, origin: LogTime) -> Self {
        Self {
            log: enabled.then(|| AppLog::with_prefix(root, origin, "hmd-distance-")),
            origin,
        }
    }

    pub(super) fn next_service_in(&self, notice_wait: Option<Duration>) -> Option<Duration> {
        if self.log.is_some() {
            Some(
                notice_wait
                    .unwrap_or(Duration::from_secs(1))
                    .min(Duration::from_secs(1)),
            )
        } else {
            notice_wait
        }
    }

    #[cfg(windows)]
    pub(super) fn service(&mut self, client: &Client) {
        if self.log.is_some()
            && let Some(batch) = client.take_hmd_distances()
        {
            self.write(batch.at, &batch.rows);
        }
    }

    fn write(&mut self, at: Duration, rows: &[TrackerDistance]) {
        if let Some(log) = &mut self.log {
            let elapsed = i64::try_from(at.as_millis()).unwrap_or(i64::MAX);
            let at = LogTime(self.origin.0.saturating_add(elapsed));
            for row in rows {
                log.write(at, &row.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hmd_distance::{DistancePose, measure};
    use crate::paths::TestDirectory;
    use openut_core::time::{LogDate, UtcOffset};
    use std::cell::Cell;
    use std::fs;

    fn start() -> LogTime {
        LogTime::from_local(
            LogDate {
                year: 2026,
                month: 12,
                day: 3,
            },
            23,
            59,
            59,
            0,
            UtcOffset(0),
        )
        .unwrap()
    }

    fn rows() -> Vec<TrackerDistance> {
        let hmd = DistancePose {
            position: [1.234567, 2.345678, -3.456789],
            valid: true,
        };
        measure(
            hmd,
            [
                (
                    3,
                    DistancePose {
                        position: [1.534567, 1.145678, -3.056789],
                        valid: true,
                    },
                ),
                (
                    4,
                    DistancePose {
                        position: [0.0; 3],
                        valid: false,
                    },
                ),
            ],
        )
    }

    #[test]
    fn distance_deadline_services_each_second_without_a_notice_sink_during_two_second_log_polls() {
        let (config, _) = crate::config::WatchConfig::parse(
            "watch.hmd_distance = true\nwatch.poll_ms = 2000\nnotify.steamvr = false",
        )
        .unwrap();
        let distance = HmdDistanceLog::new(config.hmd_distance, None, start());
        let clock = Cell::new(0_i64);
        let mut observed = Vec::new();
        super::super::drive(
            Duration::from_millis(config.poll_ms),
            || LogTime(clock.get()),
            |delay| clock.set(clock.get() + i64::try_from(delay.as_millis()).unwrap()),
            |at, poll_logs| {
                observed.push((at.0, poll_logs));
                Ok((at.0 < 3_000).then(|| super::super::NextWake {
                    more_logs: false,
                    notice_wait: distance.next_service_in(None),
                }))
            },
        )
        .unwrap();
        assert_eq!(
            observed,
            [(0, true), (1_000, false), (2_000, true), (3_000, false)]
        );
        assert_eq!(
            distance.next_service_in(Some(Duration::from_millis(50))),
            Some(Duration::from_millis(50))
        );
        let disabled = HmdDistanceLog::new(false, None, start());
        assert_eq!(disabled.next_service_in(None), None);
        assert_eq!(
            disabled.next_service_in(Some(Duration::from_secs(2))),
            Some(Duration::from_secs(2))
        );
    }

    #[test]
    fn disabled_or_empty_logging_never_creates_a_directory_or_file() {
        let directory = TestDirectory::new().unwrap();
        let absent = directory.0.join("no-distance-log");
        let mut disabled = HmdDistanceLog::new(false, Some(absent.clone()), start());
        disabled.write(Duration::ZERO, &rows());
        assert!(!absent.exists());
        let mut enabled = HmdDistanceLog::new(true, Some(absent.clone()), start());
        enabled.write(Duration::ZERO, &[]);
        assert!(!absent.exists());
    }

    #[test]
    fn writes_separate_daily_files_and_expires_only_recognized_logs_after_fourteen_days() {
        let directory = TestDirectory::new().unwrap();
        for name in [
            "openut-20261118.log",
            "hmd-distance-20261118.log",
            "hmd-distance-20261119.log",
            "unrelated-20261118.log",
            "hmd-distance-20261118.csv",
        ] {
            fs::write(directory.0.join(name), "keep only within retention").unwrap();
        }
        let mut output = HmdDistanceLog::new(true, Some(directory.0.clone()), start());
        output.write(Duration::ZERO, &rows());
        output.write(Duration::from_secs(1), &rows());
        assert!(!directory.0.join("openut-20261118.log").exists());
        assert!(!directory.0.join("hmd-distance-20261118.log").exists());
        for name in [
            "hmd-distance-20261119.log",
            "unrelated-20261118.log",
            "hmd-distance-20261118.csv",
        ] {
            assert!(directory.0.join(name).exists());
        }
        for (day, stamp) in [
            ("20261203", "2026-12-03 23:59:59.000"),
            ("20261204", "2026-12-04 00:00:00.000"),
        ] {
            let text =
                fs::read_to_string(directory.0.join(format!("hmd-distance-{day}.log"))).unwrap();
            assert_eq!(text.lines().count(), 2);
            assert!(text.contains(&format!(
                "{stamp} UTC tracker=3 valid=true distance_m=1.30 horizontal_m=0.50 height_m=-1.20"
            )));
            assert!(text.contains("tracker=4 valid=false\n"));
            for private in [
                "1.234567",
                "2.345678",
                "-3.456789",
                "1.534567",
                "1.145678",
                "-3.056789",
            ] {
                assert!(!text.contains(private));
            }
        }
        assert!(!directory.0.join("openut-20261203.log").exists());
    }
}
