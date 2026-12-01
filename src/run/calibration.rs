//! Connects the pure calibration flow to live SteamVR, the bridge, and storage.

use std::io::{self, Write};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openut_space::calib::{CalibrationConfig, TimedSample};

use crate::calib_flow::{CalibrationFlow, CalibrationRecord, CalibrationStatus};
use crate::config::RunConfig;
use crate::steamvr::{
    self,
    board::{BoardAction, Dashboard},
    client::{Client, ClientEvent, PoseDiagnostics},
};
use crate::{calib_attempt, calib_attempt_report, calib_file};

use super::pipeline::Pipeline;
use super::windows::AppLog;

const POLL_INTERVAL: Duration = Duration::from_millis(33);

struct SamplingDiagnostics {
    window: RangeInclusive<Duration>,
    epoch_dropped: u64,
    time_dropped: u64,
}

pub(super) struct CalibrationRuntime {
    origin: Instant,
    path: Option<PathBuf>,
    attempts_path: Option<PathBuf>,
    flow: CalibrationFlow,
    client: Option<Client>,
    board: Option<Dashboard>,
    connection_epoch: Option<u64>,
    sampling: Option<SamplingDiagnostics>,
    next_poll: Duration,
    last_notice: Option<&'static str>,
}

impl CalibrationRuntime {
    pub(super) fn start(origin: Instant, config: RunConfig, log: &mut AppLog) -> Self {
        let path = std::env::var_os("APPDATA")
            .map(|root| PathBuf::from(root).join("OpenUT").join("calibration.json"));
        let attempts_path = std::env::var_os("LOCALAPPDATA").map(|root| {
            PathBuf::from(root)
                .join("OpenUT")
                .join("calibration-attempts")
        });
        let saved = path
            .as_deref()
            .and_then(|path| match calib_file::read(path) {
                Ok(saved) => saved,
                Err(error) => {
                    log.write(format_args!(
                        "キャリブレーションを読み取れません（{}）。",
                        error.kind()
                    ));
                    None
                }
            });
        let client = match steamvr::start(origin) {
            Ok(client) => Some(client),
            Err(error) => {
                log.write(format_args!(
                    "SteamVR の接続を監視できません（{}）。",
                    error.kind()
                ));
                None
            }
        };
        let board = client.as_ref().and_then(|_| match Dashboard::new() {
            Ok(board) => Some(board),
            Err(error) => {
                log.write(format_args!(
                    "SteamVR のダッシュボードを表示できません（{error}）。"
                ));
                None
            }
        });
        let flow = calibration_flow(config, saved);
        Self {
            origin,
            path,
            attempts_path,
            flow,
            client,
            board,
            connection_epoch: None,
            sampling: None,
            next_poll: Duration::ZERO,
            last_notice: None,
        }
    }

    pub(super) fn apply_to(&self, pipeline: &mut Pipeline) {
        let (axis_map, calibration) = self.flow.active();
        pipeline.set_calibration(axis_map, calibration);
    }

    pub(super) fn usable_for_current_space(&self) -> bool {
        self.flow.usable_in_current_space()
    }

    /// Applies the map setup signal once software may have changed the old map.
    #[cfg(feature = "unverified-commands")]
    pub(super) fn invalidate_for_setup(
        &mut self,
        config: RunConfig,
        pipeline: &mut Pipeline,
        log: &mut AppLog,
    ) {
        let now = self.origin.elapsed();
        self.flow.cancel_at(now);
        if let Some(client) = &self.client {
            sync_sampling(client, &mut self.sampling, &mut self.flow, now);
        }
        self.record_attempts(log);
        self.flow = calibration_flow(config, None);
        self.last_notice = None;
        self.apply_to(pipeline);
        if let Some(path) = self.path.as_deref()
            && let Err(error) = calib_file::invalidate(path)
        {
            log.write(format_args!(
                "キャリブレーションのやり直しが必要なことを保存できません（{}）。",
                error.kind()
            ));
        }
    }

    pub(super) fn add_tracker(&mut self, tracker: u32, sample: TimedSample) {
        self.flow.add_tracker(tracker, sample);
    }

    pub(super) fn poll(
        &mut self,
        pipeline: &mut Pipeline,
        out: &mut impl Write,
        log: &mut AppLog,
    ) -> io::Result<()> {
        let now = self.origin.elapsed();
        if now < self.next_poll {
            return Ok(());
        }
        self.next_poll = now.saturating_add(POLL_INTERVAL);
        if let Some(client) = &self.client {
            let state = client.state();
            let epoch = state.connected.then_some(state.connection_epoch);
            if epoch != self.connection_epoch {
                self.flow.set_fingerprint_at(None, now);
                self.connection_epoch = epoch;
            }
            self.flow.set_fingerprint_at(state.fingerprint, now);
            sync_sampling(client, &mut self.sampling, &mut self.flow, now);
            for event in client.events() {
                let ClientEvent::Mouse(event) = event else {
                    continue;
                };
                let action = self
                    .board
                    .as_ref()
                    .and_then(|board| board.press(state, event));
                match action {
                    Some(BoardAction::Start) => {
                        self.flow.start_at(now, unix_now_ms());
                    }
                    Some(BoardAction::Cancel) => self.flow.cancel_at(now),
                    None => continue,
                }
                sync_sampling(client, &mut self.sampling, &mut self.flow, now);
            }
            if let Some(sampling) = &mut self.sampling {
                for batch in client.samples() {
                    if Some(batch.connection_epoch) != epoch {
                        sampling.epoch_dropped += batch.pose_count();
                        continue;
                    }
                    for controller in batch.controllers {
                        if !self
                            .flow
                            .add_controller(controller.device, controller.sample)
                        {
                            sampling.time_dropped += 1;
                        }
                    }
                }
            }
            let latest = client.state();
            let now = self.origin.elapsed();
            if latest.connection_epoch != state.connection_epoch
                || latest.connected != state.connected
            {
                self.flow.set_fingerprint_at(None, now);
            } else {
                self.flow.set_fingerprint_at(latest.fingerprint, now);
            }
            let candidate = self.flow.tick(now, unix_now_ms() / 1_000);
            sync_sampling(client, &mut self.sampling, &mut self.flow, now);
            if let Some(record) = candidate {
                let stored = self
                    .path
                    .as_deref()
                    .map(|path| calib_file::write(path, &record));
                self.flow.finish_save(matches!(&stored, Some(Ok(()))));
                match stored {
                    Some(Ok(())) => {
                        let (axis_map, calibration) = self.flow.active();
                        pipeline.set_calibration(axis_map, calibration);
                        log.write(format_args!("キャリブレーションを保存しました。位置の残差 {:.1} mm、サンプル {} 件。",
                            record.position_rms_m * 1_000.0, record.sample_count));
                    }
                    Some(Err(error)) => {
                        writeln!(out, "キャリブレーションの結果を保存できませんでした。")?;
                        log.write(format_args!(
                            "キャリブレーションを保存できません（{}）。",
                            error.kind()
                        ));
                    }
                    None => {
                        writeln!(out, "キャリブレーションの保存先が見つかりません。")?;
                        log.write(format_args!("APPDATA を取得できません。"));
                    }
                }
            }
            if let Some(board) = &mut self.board
                && let Err(error) = board.update(client, latest, &self.flow.view())
            {
                log.write(format_args!(
                    "SteamVR のダッシュボードを表示できません（{error}）。"
                ));
            }
        }
        self.record_attempts(log);
        let view = self.flow.view();
        let notice = if view.needs_recalibration {
            Some("SteamVR の空間が変わりました。キャリブレーションをやり直してください。")
        } else {
            match view.status {
                CalibrationStatus::Needed => Some("キャリブレーションが必要です。"),
                CalibrationStatus::Completed { .. } => Some("キャリブレーションが完了しました。"),
                _ => None,
            }
        };
        if let Some(notice) = notice
            && self.last_notice != Some(notice)
        {
            writeln!(out, "{notice}")?;
            log.write(format_args!("{notice}"));
        }
        self.last_notice = notice;
        Ok(())
    }

    pub(super) fn finish(&mut self, log: &mut AppLog) {
        let now = self.origin.elapsed();
        self.flow.cancel_at(now);
        if let Some(client) = &self.client {
            sync_sampling(client, &mut self.sampling, &mut self.flow, now);
        }
        self.record_attempts(log);
    }

    fn record_attempts(&mut self, log: &mut AppLog) {
        for attempt in self.flow.take_attempts() {
            let mut report = Vec::new();
            if calib_attempt_report::write_report(&mut report, &attempt).is_ok() {
                for line in String::from_utf8_lossy(&report).lines() {
                    log.write(format_args!("{line}"));
                }
            }
            match &self.attempts_path {
                Some(path) => {
                    if let Err(error) = calib_attempt::write(path, &attempt.trace) {
                        log.write(format_args!(
                            "キャリブレーションの試行を保存できません（{}）。",
                            error.kind()
                        ));
                    }
                }
                None => log.write(format_args!(
                    "キャリブレーションの試行の保存先が見つかりません。"
                )),
            }
        }
    }
}

impl Drop for CalibrationRuntime {
    fn drop(&mut self) {
        if let Some(client) = &mut self.client {
            if let Some(board) = &mut self.board {
                board.shutdown(client);
            }
            client.shutdown();
        }
    }
}

fn calibration_flow(config: RunConfig, saved: Option<CalibrationRecord>) -> CalibrationFlow {
    CalibrationFlow::new(
        CalibrationConfig {
            fix_scale: config.calibration_fix_scale,
            ..CalibrationConfig::default()
        },
        config.axis_map,
        saved,
    )
}

fn sync_sampling(
    client: &Client,
    sampling: &mut Option<SamplingDiagnostics>,
    flow: &mut CalibrationFlow,
    now: Duration,
) {
    if let Some(window) = flow.collection_window() {
        if sampling.is_none() {
            *sampling = Some(SamplingDiagnostics {
                window,
                epoch_dropped: 0,
                time_dropped: 0,
            });
            client.set_calibration(true);
        }
    } else if let Some(sampling) = sampling.take() {
        let started_at = *sampling.window.start();
        let cutoff = now.min(*sampling.window.end());
        let mut diagnostics: PoseDiagnostics = client.end_calibration_in(started_at..=cutoff);
        diagnostics.epoch_dropped += sampling.epoch_dropped;
        diagnostics.time_dropped += sampling.time_dropped;
        let started_at_ms = u64::try_from(started_at.as_millis()).unwrap_or(u64::MAX);
        for rejected in &mut diagnostics.rejected_controllers {
            rejected.at_ms = rejected.at_ms.saturating_sub(started_at_ms);
        }
        flow.attach_steamvr_diagnostics(diagnostics);
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}
