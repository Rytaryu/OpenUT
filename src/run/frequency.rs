//! Persist the selected frequency and retain only per-connection applied values.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use openut_runtime::{ConnId, Slot};
#[cfg(any(windows, test))]
use openut_runtime::{Send, SendKind, SendOutcome, Validity};

use crate::config::{RunConfig, WatchConfig};
use crate::hub_camera_rate::{self, CameraRate, Source};
use crate::paths::AppPaths;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrequencySnapshot {
    pub rate: CameraRate,
    pub source: Source,
    pub pending: bool,
}

struct State {
    rate: CameraRate,
    source: Source,
    connections: [Option<ConnId>; Slot::COUNT],
    applied: [Option<(ConnId, CameraRate)>; Slot::COUNT],
}

#[derive(Clone)]
pub struct FrequencySettings {
    config: Option<PathBuf>,
    state: Arc<Mutex<State>>,
}

impl FrequencySettings {
    /// Read the Hub preference once, before starting the tracking worker.
    pub fn open(config_path: Option<&Path>) -> Self {
        let paths = AppPaths::resolve(config_path, None);
        let (config, _) = RunConfig::read(paths.config.as_deref());
        let hub = if config.k4.camera_fps.is_none() {
            let (watch, _) = WatchConfig::read(paths.config.as_deref());
            crate::discover::log_dir(None, watch.log_dir.as_deref()).and_then(|folder| {
                hub_camera_rate::read(&folder)
                    .inspect_err(|error| {
                        crate::watcher::log_ui_failure(
                            "VIVE Hub の電源周波数の読み取り",
                            error.kind(),
                        );
                    })
                    .ok()
                    .flatten()
            })
        } else {
            None
        };
        let (rate, source) = hub_camera_rate::camera_rate(config.k4.camera_fps, hub);
        Self::new(paths.config, rate, source)
    }

    pub(super) fn new(config: Option<PathBuf>, rate: CameraRate, source: Source) -> Self {
        Self {
            config,
            state: Arc::new(Mutex::new(State {
                rate,
                source,
                connections: [None; Slot::COUNT],
                applied: [None; Slot::COUNT],
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn snapshot(&self) -> FrequencySnapshot {
        let state = self.lock();
        FrequencySnapshot {
            rate: state.rate,
            source: state.source,
            pending: state.applied.iter().enumerate().any(|(index, applied)| {
                applied.is_some_and(|(conn, rate)| {
                    state.connections[index] == Some(conn) && rate != state.rate
                })
            }),
        }
    }

    /// Persist even a repeated choice. This method never queues a device command.
    pub fn select(&self, fps: u8) -> Result<(), String> {
        let result = CameraRate::from_fps(fps)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
            .and_then(|rate| self.select_with(rate, RunConfig::save_camera_rate));
        result.map_err(|error| {
            crate::watcher::log_ui_failure("電源周波数の保存", error.kind());
            "設定を保存できませんでした".to_owned()
        })
    }

    fn select_with(
        &self,
        rate: CameraRate,
        persist: impl FnOnce(&Path, u8) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut state = self.lock();
        let path = self.config.as_deref().ok_or(io::ErrorKind::NotFound)?;
        persist(path, rate.fps())?;
        state.rate = rate;
        state.source = Source::Setting;
        Ok(())
    }

    #[cfg(any(windows, test))]
    pub(super) fn observe_connections(&self, connections: [Option<ConnId>; Slot::COUNT]) {
        let mut state = self.lock();
        state.connections = connections;
        for (index, conn) in connections.into_iter().enumerate() {
            if state.applied[index].is_some_and(|(applied, _)| Some(applied) != conn) {
                state.applied[index] = None;
            }
        }
    }

    #[cfg(any(windows, test))]
    pub(super) fn sent(&self, send: Send, rate: CameraRate, outcome: SendOutcome) {
        if send.kind != SendKind::CameraRate || outcome != SendOutcome::Sent {
            return;
        }
        let Validity::Connection { conn, .. } = send.valid else {
            return;
        };
        let mut state = self.lock();
        let index = send.target.slot.index();
        if state.connections[index] == Some(conn) {
            state.applied[index] = Some((conn, rate));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use openut_dongle::record::TrackerLabel;
    use openut_runtime::{DropReason, SendReason, SendSeq, Target};

    use super::*;

    fn settings() -> FrequencySettings {
        FrequencySettings::new(
            Some(PathBuf::from("synthetic-config.toml")),
            CameraRate::Hz50,
            Source::Hub,
        )
    }

    fn send(conn: ConnId) -> Send {
        Send {
            seq: SendSeq(1),
            kind: SendKind::CameraRate,
            reason: SendReason::Initialize,
            target: Target {
                slot: Slot::new(0).unwrap(),
                label: TrackerLabel('A'),
            },
            valid: Validity::Connection {
                conn,
                host: None,
                wifi: None,
            },
            at_ms: 0,
        }
    }

    #[test]
    fn same_choice_pins_a_hub_value_only_after_persistence_succeeds() {
        let settings = settings();
        let calls = Cell::new(0);
        settings
            .select_with(CameraRate::Hz50, |_, fps| {
                calls.set(calls.get() + 1);
                assert_eq!(fps, 50);
                Ok(())
            })
            .unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(
            settings.snapshot(),
            FrequencySnapshot {
                rate: CameraRate::Hz50,
                source: Source::Setting,
                pending: false
            }
        );
    }

    #[test]
    fn selecting_the_displayed_hub_value_persists_it_without_a_device_send_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = crate::paths::TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        std::fs::write(&path, "[notify]\nsteamvr = false\n[k4]\nsend_gap_ms = 17\n")?;
        let settings = FrequencySettings::new(Some(path.clone()), CameraRate::Hz50, Source::Hub);
        settings.select(50)?;
        assert_eq!(settings.snapshot().source, Source::Setting);
        let saved: toml::Table = toml::from_str(&std::fs::read_to_string(path)?)?;
        assert_eq!(saved["tracker"]["camera_fps"].as_integer(), Some(50));
        assert_eq!(saved["notify"]["steamvr"].as_bool(), Some(false));
        assert_eq!(saved["k4"]["send_gap_ms"].as_integer(), Some(17));
        assert!(!settings.snapshot().pending);
        Ok(())
    }

    #[test]
    fn persistence_failure_keeps_the_value_source_and_pending_state() {
        let settings = settings();
        let before = settings.snapshot();
        assert!(
            settings
                .select_with(CameraRate::Hz60, |_, _| Err(
                    io::ErrorKind::PermissionDenied.into()
                ))
                .is_err()
        );
        assert_eq!(settings.snapshot(), before);
        settings
            .select_with(CameraRate::Hz60, |_, _| Ok(()))
            .unwrap();
        assert_eq!(settings.snapshot().rate, CameraRate::Hz60);
        assert_eq!(settings.snapshot().source, Source::Setting);
    }

    #[test]
    fn a_failed_change_cannot_clear_an_existing_pending_connection() {
        let settings = settings();
        settings.observe_connections([Some(ConnId(1)), None, None, None, None]);
        settings.sent(send(ConnId(1)), CameraRate::Hz50, SendOutcome::Sent);
        settings
            .select_with(CameraRate::Hz60, |_, _| Ok(()))
            .unwrap();
        let before = settings.snapshot();
        assert!(before.pending);
        assert!(
            settings
                .select_with(CameraRate::Hz50, |_, _| Err(
                    io::ErrorKind::PermissionDenied.into()
                ))
                .is_err()
        );
        assert_eq!(settings.snapshot(), before);
    }

    #[test]
    fn an_old_value_stays_pending_only_for_its_current_connection() {
        let settings = settings();
        let conn = ConnId(1);
        settings.observe_connections([Some(conn), None, None, None, None]);
        settings.sent(send(conn), CameraRate::Hz50, SendOutcome::Sent);
        settings
            .select_with(CameraRate::Hz60, |_, _| Ok(()))
            .unwrap();
        assert!(settings.snapshot().pending);
        settings.observe_connections([Some(ConnId(2)), None, None, None, None]);
        assert!(!settings.snapshot().pending);
        settings.sent(send(conn), CameraRate::Hz50, SendOutcome::Sent);
        assert!(
            !settings.snapshot().pending,
            "a late receipt from the previous connection is ignored"
        );
        settings.sent(send(ConnId(2)), CameraRate::Hz60, SendOutcome::Sent);
        assert!(!settings.snapshot().pending);
    }

    #[test]
    fn dropped_and_failed_sends_do_not_claim_a_tracker_received_a_new_value() {
        let settings = settings();
        let conn = ConnId(1);
        settings.observe_connections([Some(conn), None, None, None, None]);
        settings
            .select_with(CameraRate::Hz60, |_, _| Ok(()))
            .unwrap();
        for outcome in [
            SendOutcome::Failed,
            SendOutcome::Dropped(DropReason::Disconnected),
        ] {
            settings.sent(send(conn), CameraRate::Hz50, outcome);
            assert!(!settings.snapshot().pending);
        }
        settings.sent(send(conn), CameraRate::Hz50, SendOutcome::Sent);
        assert!(settings.snapshot().pending);
        settings.observe_connections([None; Slot::COUNT]);
        assert!(!settings.snapshot().pending);
    }
}
