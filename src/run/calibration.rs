//! Connects the pure calibration flow to live SteamVR, the bridge, and storage.

use std::io::{self, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use openut_space::calib::{FigureEightConfig, TimedSample};

use crate::calib_flow::devices::{CalibrationDevices, TrackerRow};
use crate::calib_flow::{
    CalibrationFlow, CalibrationFlowConfig, CalibrationRecord, CalibrationStatus, SaveWriteResult,
};
use crate::calib_history::AttemptStore;
use crate::config::RunConfig;
use crate::notify::{NoticeSink, SteamVrNotice};
use crate::steamvr::{
    self,
    board::{BoardAction, Dashboard},
    client::{Client, ClientEvent, ClientState, PoseDiagnostics, SpaceObservation},
};
use crate::{calib_attempt, calib_attempt_report, calib_file, calib_history};

use super::pipeline::{Pipeline, TrackerMotion};
use super::windows::AppLog;

struct SamplingDiagnostics {
    window: RangeInclusive<Duration>,
    epoch_dropped: u64,
    time_dropped: u64,
}

pub(super) struct CalibrationRuntime {
    origin: Instant,
    path: Option<PathBuf>,
    attempt_store: AttemptStore,
    history_path: Option<PathBuf>,
    history_enabled: bool,
    pending_history_clear_at: Option<String>,
    pending_maps_clear: bool,
    flow: CalibrationFlow,
    client: Option<Client>,
    board: Option<Dashboard>,
    connection_epoch: Option<u64>,
    sampling: Option<SamplingDiagnostics>,
    pending_attempt: Option<crate::calib_flow::CalibrationAttempt>,
    pending_buttons: Vec<(u32, Duration, bool)>,
    button_start_allowed: bool,
    button_refresh_pending: bool,
    tracker_names: Vec<(u32, u32)>,

    setup_invalidation: Option<calib_file::SetupInvalidation>,
    next_poll: Duration,
    last_notice: Option<&'static str>,
    vr_notice: Option<SteamVrNotice>,
}

impl CalibrationRuntime {
    pub(super) fn start(
        origin: Instant,
        config: RunConfig,
        notice_duration: Option<Duration>,
        log: &mut AppLog,
        motion: impl FnOnce(&CalibrationFlow) -> Option<super::motion::ClientProducer>,
    ) -> Self {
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
        let flow = calibration_flow(config, saved);
        let client = match steamvr::start_with_estimation(
            origin,
            motion(&flow),
            config.estimate.mode == crate::config::EstimateMode::Estimate,
        ) {
            Ok(client) => Some(client),
            Err(error) => {
                log.write(format_args!(
                    "SteamVRの状態を確認できません（{}）。",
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
        let pending_history_clear_at = path
            .as_deref()
            .and_then(|path| calib_file::setup_invalidated(path).ok())
            .filter(|&invalidated| invalidated)
            .map(|_| calib_history::timestamp(unix_now_ms()));
        let vr_notice = notice_duration.and_then(|show_for| {
            let notice = SteamVrNotice::from_system_fonts(show_for);
            if notice.is_none() {
                log.write(format_args!(
                    "VR 内の通知に使う日本語フォントが見つかりません。"
                ));
            }
            notice
        });
        Self {
            origin,
            path: path.clone(),
            attempt_store: AttemptStore::new(attempts_path),
            history_path: path
                .as_ref()
                .map(|path| path.with_file_name("calibration-history.json")),
            history_enabled: config.calibration_scale_history,
            pending_maps_clear: pending_history_clear_at.is_some(),
            pending_history_clear_at,
            flow,
            client,
            board,
            connection_epoch: None,
            sampling: None,
            pending_attempt: None,
            pending_buttons: Vec::new(),
            button_start_allowed: false,
            button_refresh_pending: false,
            tracker_names: Vec::new(),

            setup_invalidation: None,
            next_poll: Duration::ZERO,
            last_notice: None,
            vr_notice,
        }
    }

    /// Notices go to VR while SteamVR is connected. Like the log watcher, use the
    /// desktop instead if the notice's font is missing.
    pub(super) fn steamvr_shows_notices(&self, enabled: bool) -> bool {
        (!enabled || self.vr_notice.is_some())
            && self
                .client
                .as_ref()
                .is_some_and(|client| client.state().connected)
    }

    pub(super) fn notice_sink(&mut self) -> Option<&mut dyn NoticeSink> {
        self.vr_notice
            .as_mut()
            .map(|notice| notice as &mut dyn NoticeSink)
    }

    /// Notice delivery is best effort and must not stop tracker output.
    pub(super) fn service_notice(&mut self, log: &mut AppLog) {
        let Some((client, notice)) = self.client.as_ref().zip(self.vr_notice.as_mut()) else {
            return;
        };
        if let Err(error) = notice.update(client, Instant::now()) {
            log.write(format_args!(
                "VR 内に通知を表示できません（{}）。",
                error.kind()
            ));
        }
        if let Some(line) = notice.take_layer_warning() {
            log.write(format_args!("{line}"));
        }
    }

    pub(super) fn apply_to(&self, pipeline: &mut Pipeline) {
        let (axis_map, calibration) = self.flow.active();
        let present = self.flow.has_active_calibration();
        pipeline.set_recorded_calibration(axis_map, present.then_some(calibration));
    }

    pub(super) fn client_state(&self) -> Option<crate::steamvr::client::ClientState> {
        self.client.as_ref().map(Client::state)
    }

    pub(super) fn reference_updates(
        &self,
    ) -> impl Iterator<Item = crate::steamvr::client::ReferenceUpdate> + '_ {
        self.client
            .iter()
            .flat_map(|client| client.reference_updates())
    }

    pub(super) fn set_estimate_enabled(&self, enabled: bool) {
        if let Some(client) = &self.client {
            client.set_estimate_enabled(enabled);
        }
    }

    pub(super) fn usable_for_current_space(&self) -> bool {
        self.flow.usable_in_current_space()
    }

    pub(super) fn is_calibrating(&self) -> bool {
        self.flow.is_calibrating()
    }

    /// Persists the marker before a map-start command is handed to the worker.
    pub(super) fn prepare_setup_invalidation(&mut self) -> io::Result<()> {
        let path = self.path.as_deref().ok_or(io::ErrorKind::NotFound)?;
        self.setup_invalidation = Some(calib_file::SetupInvalidation::prepare(path)?);
        Ok(())
    }

    pub(super) fn has_pending_setup_invalidation(&self) -> bool {
        self.setup_invalidation.is_some()
    }

    /// Once the worker might have sent a start command, keep the saved marker
    /// and remove the old transform from the running pipeline as well.
    pub(super) fn keep_setup_invalidation(
        &mut self,
        config: RunConfig,
        pipeline: &mut Pipeline,
        log: &mut AppLog,
    ) {
        self.setup_invalidation = None;
        let now = self.origin.elapsed();
        self.flow.cancel_at(now);
        if let Some(client) = &self.client {
            receive_after_samples(&mut self.flow, client, self.connection_epoch);
        }
        self.flow
            .finish_after_at(now, calib_attempt::AfterEnd::SpaceChanged);
        if let Some(client) = &self.client {
            sync_sampling(
                client,
                &mut self.sampling,
                &mut self.flow,
                &self.tracker_names,
                now,
            );
        }
        self.record_attempts(log, true);
        self.pending_history_clear_at = Some(calib_history::timestamp(unix_now_ms()));
        self.pending_maps_clear = true;
        self.flow = calibration_flow(config, None);
        if let Some(client) = &self.client {
            // Setup replaces the flow after earlier reads may have been drained.
            // Seed raw evidence once; this is not a new SteamVR observation.
            let state = client.state();
            self.flow.set_space_connection_state(state.space_settled);
            self.flow.set_fingerprint_with_cause_at(
                state.connected.then_some(state.fingerprint).flatten(),
                state.fingerprint_cause,
                now,
            );
            self.connection_epoch = state.connected.then_some(state.connection_epoch);
        }
        load_scale_history(
            self.history_path.as_deref(),
            &mut self.flow,
            self.history_enabled,
            &mut self.pending_history_clear_at,
            &mut self.pending_maps_clear,
            log,
        );
        self.last_notice = None;
        self.apply_to(pipeline);
    }

    /// When all start commands are known to have been dropped, the old map and
    /// the running transform are still valid. Restore the saved transform too.
    pub(super) fn restore_unsent_setup(&mut self, log: &mut AppLog) {
        if let Some(invalidation) = self.setup_invalidation.take()
            && let Err(error) = invalidation.restore()
        {
            log.write(format_args!(
                "前のキャリブレーションを保存し直せません（{}）。",
                error.kind()
            ));
        }
    }

    pub(super) fn add_tracker(
        &mut self,
        tracker: u32,
        sample: TimedSample,
        motion: Option<TrackerMotion>,
    ) {
        if let Some(client) = &self.client
            && (client.observe_tracker_motion(tracker, sample)
                || self.flow.is_collecting()
                || self.flow.after_window().is_some())
        {
            if let Some(motion) = motion.filter(|motion| motion.tracker == tracker) {
                self.flow.add_tracker_with_motion(
                    tracker,
                    sample,
                    motion.velocity_mps,
                    motion.angular_velocity_rps,
                );
            } else {
                self.flow.add_tracker(tracker, sample);
            }
        }
    }

    pub(super) fn observe_tracker_motion(&self, motion: TrackerMotion) {
        if let Some(client) = &self.client {
            match motion.sample {
                Some(sample) if motion.rotation_only => {
                    client.observe_tracker_rotation(motion.tracker, sample);
                }
                None => client.clear_tracker_motion(motion.tracker),
                // Valid tracked samples use add_tracker's existing observer.
                Some(_) => {}
            }
        }
    }

    pub(super) fn set_button_start_allowed(&mut self, allowed: bool, log: &mut AppLog) {
        self.button_refresh_pending |=
            std::mem::replace(&mut self.button_start_allowed, allowed) != allowed;
        self.flow
            .set_button_start_allowed(allowed, self.origin.elapsed());
        if !allowed {
            for (tracker, at, pressed) in self.pending_buttons.drain(..) {
                self.flow.observe_button(tracker, at, pressed);
            }
        }
        // Setup blocks collection polling, but must not leave a ByButton image visible.
        if self.button_refresh_pending {
            if let (Some(client), Some(board)) = (&self.client, &mut self.board) {
                let view = self.flow.view();
                if let Err(error) = board.update(client, client.state(), &view) {
                    log.write(format_args!(
                        "SteamVR のダッシュボードを表示できません（{error}）。"
                    ));
                    self.button_refresh_pending = false;
                } else {
                    self.button_refresh_pending = !board.uploads_settled(view);
                }
            } else {
                self.button_refresh_pending = false;
            }
        }
    }

    pub(super) fn add_button(&mut self, tracker: u32, at: Duration, pressed: bool) {
        if self.flow.button_start_allowed() && self.client.is_some() {
            self.pending_buttons.push((tracker, at, pressed));
        } else {
            self.flow.observe_button(tracker, at, pressed);
        }
    }

    pub(super) fn poll(
        &mut self,
        pipeline: &mut Pipeline,
        rows: impl FnOnce() -> Vec<TrackerRow>,
        out: &mut impl Write,
        log: &mut AppLog,
    ) -> io::Result<()> {
        let now = self.origin.elapsed();
        if !super::calibration_poll::due(&mut self.next_poll, now) {
            return Ok(());
        }
        self.tracker_names = pipeline.tracker_name_numbers();
        if let Some(client) = &self.client {
            // Drain samples captured before the boundary before the current
            // clock, space evidence, or a new attempt closes the recording.
            receive_after_samples(&mut self.flow, client, self.connection_epoch);
            let (state, observations) = client.space_observations();
            if apply_space_observations(
                &mut self.flow,
                &mut self.connection_epoch,
                state,
                observations,
                now,
                log,
                |record| write_record(self.path.as_deref(), record, self.origin),
            ) {
                pipeline.mark_motion_space_change();
            }
            log_space_steps(client, log);
            let epoch = self.connection_epoch;
            if let Some(devices) =
                super::calibration_poll::devices(state.connected, self.board.is_some(), || {
                    let mut trackers = pipeline.calibration_devices();
                    for tracker in &mut trackers {
                        tracker.moving = client.tracker_moving(tracker.device, now);
                    }
                    CalibrationDevices::build(
                        &client.controller_devices(now),
                        &rows(),
                        &trackers,
                        now,
                    )
                })
            {
                self.flow.set_devices(devices);
            }
            sync_sampling(
                client,
                &mut self.sampling,
                &mut self.flow,
                &self.tracker_names,
                now,
            );
            let mut visibility = Vec::new();
            for event in client.events() {
                if let ClientEvent::OverlayImageFailed {
                    handle,
                    connection_epoch,
                } = &event
                    && let Some(notice) = &mut self.vr_notice
                {
                    notice.image_failed(*connection_epoch, *handle);
                }
                let event = match event {
                    ClientEvent::CalibrationVisibility {
                        visible,
                        at,
                        connection_epoch,
                    } if Some(connection_epoch) == epoch => {
                        visibility.push((visible, at));
                        continue;
                    }
                    ClientEvent::Mouse(event) => event,
                    _ => continue,
                };
                let action = self
                    .board
                    .as_mut()
                    .and_then(|board| board.press(state, event));
                match action {
                    Some(BoardAction::Start) => {
                        if write_pending_attempt(
                            self.pending_attempt.take(),
                            self.board.as_mut(),
                            &mut self.attempt_store,
                            log,
                        ) {
                            write_upload_report(Some(client), log);
                        }
                        load_scale_history(
                            self.history_path.as_deref(),
                            &mut self.flow,
                            self.history_enabled,
                            &mut self.pending_history_clear_at,
                            &mut self.pending_maps_clear,
                            log,
                        );
                        if self.flow.start_at(now, unix_now_ms()) {
                            log_scale_prior(&self.flow, log);
                        }
                        record_attempts(
                            &mut self.flow,
                            &mut self.pending_attempt,
                            self.board.as_mut(),
                            &mut self.attempt_store,
                            Some(client),
                            log,
                            true,
                        );
                    }
                    Some(BoardAction::Cancel) => self.flow.cancel_at(now),
                    Some(BoardAction::Finish) => {
                        self.flow.acknowledge_completed(now);
                    }
                    Some(BoardAction::RetrySave) => {
                        if self.flow.retry_save(now) {
                            if write_pending_attempt(
                                self.pending_attempt.take(),
                                self.board.as_mut(),
                                &mut self.attempt_store,
                                log,
                            ) {
                                write_upload_report(Some(client), log);
                            }
                            client.restart_dashboard_upload_diagnostics();
                        }
                    }
                    None => continue,
                }
                sync_sampling(
                    client,
                    &mut self.sampling,
                    &mut self.flow,
                    &self.tracker_names,
                    now,
                );
            }
            // Preserve event order, then recover the latest value if its event
            // was dropped because the notification queue was full.
            self.flow.apply_button_updates(
                std::mem::take(&mut self.pending_buttons),
                visibility,
                client.calibration_visibility(),
            );
            if self.flow.button_start_pending(now) {
                load_scale_history(
                    self.history_path.as_deref(),
                    &mut self.flow,
                    self.history_enabled,
                    &mut self.pending_history_clear_at,
                    &mut self.pending_maps_clear,
                    log,
                );
            }
            if self.flow.start_button_at(now, unix_now_ms()) {
                log_scale_prior(&self.flow, log);
                // The button path starts the flow before enabling its new sampling trial.
                // Flush the previous trace and board measurements first, as for laser Start.
                if write_pending_attempt(
                    self.pending_attempt.take(),
                    self.board.as_mut(),
                    &mut self.attempt_store,
                    log,
                ) {
                    write_upload_report(Some(client), log);
                }
                record_attempts(
                    &mut self.flow,
                    &mut self.pending_attempt,
                    self.board.as_mut(),
                    &mut self.attempt_store,
                    Some(client),
                    log,
                    true,
                );
                sync_sampling(
                    client,
                    &mut self.sampling,
                    &mut self.flow,
                    &self.tracker_names,
                    now,
                );
            }
            if self.sampling.is_some() {
                for batch in client.samples() {
                    if Some(batch.connection_epoch) != epoch {
                        if let Some(sampling) = &mut self.sampling {
                            sampling.epoch_dropped += batch.pose_count();
                        }
                        continue;
                    }
                    for controller in batch.controllers {
                        if !self.flow.add_controller_with_hand(
                            controller.device,
                            controller.sample,
                            controller.hand,
                        ) && let Some(sampling) = &mut self.sampling
                        {
                            sampling.time_dropped += 1;
                        }
                    }
                }
            }
            let (latest, observations) = client.space_observations();
            let now = self.origin.elapsed();
            if apply_space_observations(
                &mut self.flow,
                &mut self.connection_epoch,
                latest,
                observations,
                now,
                log,
                |record| write_record(self.path.as_deref(), record, self.origin),
            ) {
                pipeline.mark_motion_space_change();
            }
            if self.flow.tick(now, unix_now_ms() / 1_000).is_some() {
                self.flow.fitted_at(self.origin.elapsed());
            }
            // Publish provisional T1/T2 before attempting persistence.
            self.apply_to(pipeline);
            let save_was_pending = matches!(self.flow.view().status, CalibrationStatus::Saving);
            let result =
                self.flow
                    .poll_save(self.origin.elapsed(), self.path.is_some(), |record| {
                        write_record(self.path.as_deref(), record, self.origin)
                    });
            if let Some(result) = result {
                report_save(&result, &self.flow, log, out)?;
                if result.result.is_ok()
                    && persist_scale_history(
                        &mut self.flow,
                        self.history_path.as_deref(),
                        &mut self.attempt_store,
                        log,
                    )
                {
                    self.pending_history_clear_at = None;
                }
                if result.result.is_ok() {
                    let (axis_map, calibration) = self.flow.active();
                    pipeline.set_calibration(axis_map, calibration);
                }
            } else if save_was_pending && self.path.is_none() {
                log.write(format_args!("キャリブレーションの保存先が見つかりません。"));
            }
            log_calibration_comparison(&mut self.flow, log);
            sync_sampling(
                client,
                &mut self.sampling,
                &mut self.flow,
                &self.tracker_names,
                now,
            );
            if let Some(board) = &mut self.board {
                let received_at = self.origin.elapsed();
                if let Err(error) = board.update(client, latest, &self.flow.view()) {
                    log.write(format_args!(
                        "SteamVR のダッシュボードを表示できません（{error}）。"
                    ));
                }
                if let Some(at) = board.take_saving_shown(received_at) {
                    self.flow.saving_shown(at);
                }
            }
        }
        // active() includes staged T1/T2 and restores the complete previous
        // transform after cancellation, failed persistence, or space changes.
        self.apply_to(pipeline);
        self.record_attempts(log, false);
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
        self.service_notice(log);
        Ok(())
    }

    pub(super) fn finish(&mut self, log: &mut AppLog) {
        let now = self.origin.elapsed();
        if let Some(client) = &self.client {
            receive_after_samples(&mut self.flow, client, self.connection_epoch);
        }
        self.flow.cancel_at(now);
        if let Some(client) = &self.client {
            let (state, observations) = client.space_observations();
            apply_space_observations(
                &mut self.flow,
                &mut self.connection_epoch,
                state,
                observations,
                now,
                log,
                |record| write_record(self.path.as_deref(), record, self.origin),
            );
            log_space_steps(client, log);
        }
        self.flow.set_overlay_visible(false);
        if let Some(result) = self.flow.poll_save(now, self.path.is_some(), |record| {
            write_record(self.path.as_deref(), record, self.origin)
        }) {
            let _ = report_save(&result, &self.flow, log, &mut io::sink());
            if result.result.is_ok()
                && persist_scale_history(
                    &mut self.flow,
                    self.history_path.as_deref(),
                    &mut self.attempt_store,
                    log,
                )
            {
                self.pending_history_clear_at = None;
            }
        }
        log_calibration_comparison(&mut self.flow, log);
        if let Some(client) = &self.client {
            sync_sampling(
                client,
                &mut self.sampling,
                &mut self.flow,
                &self.tracker_names,
                now,
            );
        }
        self.flow.shutdown_at(self.origin.elapsed());
        self.record_attempts(log, true);
    }

    fn record_attempts(&mut self, log: &mut AppLog, force: bool) {
        record_attempts(
            &mut self.flow,
            &mut self.pending_attempt,
            self.board.as_mut(),
            &mut self.attempt_store,
            self.client.as_ref(),
            log,
            force,
        );
    }
}

fn receive_after_samples(flow: &mut CalibrationFlow, client: &Client, epoch: Option<u64>) {
    if flow.after_window().is_some()
        && let Some(epoch) = epoch
    {
        for batch in client.after_samples(epoch) {
            for controller in batch.controllers {
                flow.add_controller(controller.device, controller.sample);
            }
            if let Some(tracker) = batch.steamvr_tracker {
                flow.add_steamvr_tracker(
                    tracker.device,
                    tracker.sample,
                    tracker.velocity_mps,
                    tracker.angular_velocity_rps,
                );
            }
            if let Some(controller) = batch.controller_display {
                flow.add_controller_display(
                    controller.device,
                    controller.sample,
                    controller.horizon_s,
                );
            }
            if let Some(tracker) = batch.steamvr_tracker_display {
                flow.add_steamvr_tracker_display(tracker.device, tracker.sample, tracker.horizon_s);
            }
        }
    }
}

fn record_attempts(
    flow: &mut CalibrationFlow,
    pending: &mut Option<crate::calib_flow::CalibrationAttempt>,
    mut board: Option<&mut Dashboard>,
    storage: &mut AttemptStore,
    client: Option<&Client>,
    log: &mut AppLog,
    force: bool,
) {
    for attempt in flow.take_attempts() {
        if pending.is_some() {
            write_pending_attempt(pending.take(), board.as_deref_mut(), storage, log);
            write_upload_report(client, log);
        }
        *pending = Some(attempt);
    }
    if pending.is_some()
        && (force
            || pending
                .as_ref()
                .is_some_and(|attempt| attempt.trace.after.is_some())
            || board
                .as_ref()
                .is_none_or(|board| board.uploads_settled(flow.view())))
    {
        write_pending_attempt(pending.take(), board, storage, log);
        write_upload_report(client, log);
    }
}

fn write_pending_attempt(
    attempt: Option<crate::calib_flow::CalibrationAttempt>,
    board: Option<&mut Dashboard>,
    storage: &mut AttemptStore,
    log: &mut AppLog,
) -> bool {
    let dashboard = board.map(Dashboard::take_diagnostics);
    let Some(mut attempt) = attempt else {
        return false;
    };
    attempt.trace.dashboard = dashboard;
    let mut report = Vec::new();
    if calib_attempt_report::write_summary(&mut report, &attempt).is_ok() {
        for line in String::from_utf8_lossy(&report).lines() {
            log.write(format_args!("{line}"));
        }
    }
    match storage.directory() {
        Some(_) => {
            if let Err(error) = storage.write(&attempt.trace) {
                log.write(format_args!(
                    "キャリブレーションの試行を保存できません（{}）。",
                    error
                ));
            }
        }
        None => log.write(format_args!(
            "キャリブレーションの試行の保存先が見つかりません。"
        )),
    }
    true
}

fn write_upload_report(client: Option<&Client>, log: &mut AppLog) {
    let uploads = client
        .map(Client::take_dashboard_upload_diagnostics)
        .unwrap_or_default();
    log.write(format_args!(
        "キャリブレーションの画面の送信 {} 回（Texture {} 回、Raw {} 回、失敗 {} 回、1 回の時間: 平均 {:.3} ms、最大 {:.3} ms）。",
        uploads.uploads,
        uploads.texture_uploads,
        uploads.raw_uploads,
        uploads.failed,
        uploads.average_ms(),
        uploads.max_elapsed.as_secs_f64() * 1_000.0
    ));
}

fn load_scale_history(
    path: Option<&Path>,
    flow: &mut CalibrationFlow,
    enabled: bool,
    pending_clear: &mut Option<String>,
    pending_maps_clear: &mut bool,
    log: &mut AppLog,
) {
    let maps = path.map(|path| {
        let path = path.with_file_name(calib_history::MAPS_FILENAME);
        if *pending_maps_clear {
            calib_history::clear_maps(&path)?;
            *pending_maps_clear = false;
            // A completed setup must never reuse evidence from its old map.
            Ok(Default::default())
        } else {
            calib_history::read_maps(&path)
        }
    });
    let maps = match maps {
        Some(Ok(maps)) => Some(maps),
        Some(Err(error)) => {
            let operation = if *pending_maps_clear {
                "消去"
            } else {
                "読み取り"
            };
            log.write(format_args!(
                "取っておいた倍率の履歴の{operation}に失敗しました（{}）。",
                error.kind()
            ));
            None
        }
        None => None,
    };
    flow.set_scale_history_maps(maps);
    let clearing = pending_clear.is_some();
    let history = match path.map(|path| calib_history::read_for_attempt(path, pending_clear)) {
        Some(Ok(history)) => {
            if clearing {
                log.write(format_args!("倍率の履歴: セットアップで消去しました。"));
            }
            history
        }
        result => {
            if let Some(Err(error)) = result {
                let operation = if clearing { "消去" } else { "読み取り" };
                log.write(format_args!(
                    "倍率の履歴の{}に失敗しました。空の履歴を使います（{}）。",
                    operation,
                    error.kind()
                ));
            }
            let mut history = openut_space::calib::ScaleHistory::default();
            if let Some(at) = pending_clear.as_ref() {
                history.clear_for_setup(at.clone());
            }
            history
        }
    };
    flow.set_scale_history(history, enabled);
}

fn log_scale_prior(flow: &CalibrationFlow, log: &mut AppLog) {
    let Some(prior) = flow.scale_history_prior() else {
        return;
    };
    use openut_space::calib::ScalePriorSource;
    let source = match prior.source {
        ScalePriorSource::History => "履歴",
        ScalePriorSource::TooFew => "履歴が 3 件より少ない",
        ScalePriorSource::Suspended => "前の推定が履歴から外れた",
        ScalePriorSource::Disabled => "履歴を使わない設定",
        ScalePriorSource::MapChanged => "地図が替わった",
    };
    log.write(format_args!(
        "倍率の事前分布: 中心 {:.6}、幅 {:.2}%（{}、履歴 {} 件）。",
        prior.center,
        prior.sd * 100.0,
        source,
        prior.count
    ));
}

fn persist_scale_history(
    flow: &mut CalibrationFlow,
    path: Option<&Path>,
    storage: &mut AttemptStore,
    log: &mut AppLog,
) -> bool {
    let (update, restored) = match calib_history::persist_completed_with_maps(
        flow,
        path,
        storage,
        calib_history::timestamp(unix_now_ms()),
        |kind| {
            log.write(format_args!(
            "倍率の履歴を地図ごとに保存できません（{kind}）。キャリブレーションの結果はそのまま使用します。"
        ))
        },
    ) {
        Ok(Some(update)) => update,
        Ok(None) => return false,
        Err(error) => {
            log.write(format_args!(
                "倍率の履歴を保存できません（{}）。キャリブレーションの結果はそのまま使用します。",
                error.kind()
            ));
            return false;
        }
    };
    if update.cleared_map_change {
        log.write(format_args!(
            "倍率の履歴: 地図が替わったとみて、履歴を消しました。"
        ));
    }
    if let Some(reason) = update.reason {
        use openut_space::calib::ScaleHistorySkip;
        let reason = match reason {
            ScaleHistorySkip::NotStaged => "同時推定",
            ScaleHistorySkip::Fixed => "倍率を固定した",
            ScaleHistorySkip::StaticFallback => "項なしの推定に戻した",
            ScaleHistorySkip::OutOfRange => "寄せる前の倍率が範囲の外",
            ScaleHistorySkip::Imprecise => "標準誤差が 8% を超えた",
        };
        log.write(format_args!("倍率の履歴: 入れない（{}）。", reason));
    } else if let Some(history) = flow.scale_history()
        && let Some(entry) = history.entries.last()
    {
        log.write(format_args!("倍率の履歴: {:.6}（標準誤差 {:.1}%）を入れた（{} 件目、z {:?}、外れ {}、作り直し {}）。", entry.scale, entry.se * 100.0, history.entries.len(), update.z, update.deviation, update.reset));
    }
    update.added || update.cleared_map_change || restored
}

fn write_record(
    path: Option<&Path>,
    record: &CalibrationRecord,
    origin: Instant,
) -> SaveWriteResult {
    let result = path
        .ok_or(io::ErrorKind::NotFound)
        .and_then(|path| calib_file::write(path, record).map_err(|error| error.kind()));
    SaveWriteResult {
        result,
        finished_at: origin.elapsed(),
    }
}

fn report_save(
    result: &SaveWriteResult,
    flow: &CalibrationFlow,
    log: &mut AppLog,
    out: &mut impl Write,
) -> io::Result<()> {
    match result.result {
        Ok(()) => log.write(format_args!("キャリブレーションを保存しました。")),
        Err(kind) => {
            log.write(format_args!(
                "キャリブレーションを保存できません（{kind}）。"
            ));
            if matches!(flow.view().status, CalibrationStatus::Failed(_)) {
                writeln!(out, "キャリブレーションの結果を保存できませんでした。")?;
            }
        }
    }
    Ok(())
}

impl Drop for CalibrationRuntime {
    fn drop(&mut self) {
        if let Some(client) = &mut self.client {
            if let Some(notice) = &mut self.vr_notice {
                notice.shutdown(client);
            }
            if let Some(board) = &mut self.board {
                board.shutdown(client);
            }
            client.shutdown();
        }
    }
}

fn calibration_flow(config: RunConfig, saved: Option<CalibrationRecord>) -> CalibrationFlow {
    let mut flow = CalibrationFlow::new(
        CalibrationFlowConfig {
            fit: FigureEightConfig {
                fix_scale: config.calibration_fix_scale,
                ..FigureEightConfig::default()
            },
            ..CalibrationFlowConfig::default()
        },
        config.axis_map,
        saved,
    );
    flow.set_origin_change_policy(config.space_origin_change);
    flow
}

fn sync_sampling(
    client: &Client,
    sampling: &mut Option<SamplingDiagnostics>,
    flow: &mut CalibrationFlow,
    tracker_names: &[(u32, u32)],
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
    client.set_after_capture(
        flow.after_window().map(|window| *window.end()),
        flow.after_pair()
            .and_then(|pair| pair.controller.map(|controller| (pair.tracker, controller))),
        flow.after_pair().and_then(|pair| {
            tracker_names
                .iter()
                .find_map(|&(index, number)| (index == pair.tracker).then_some(number))
        }),
    );
}

fn log_space_change(flow: &mut CalibrationFlow, log: &mut AppLog) -> bool {
    if let Some(diagnostic) = flow.take_space_change() {
        log.write(format_args!("{diagnostic}"));
        true
    } else {
        false
    }
}

fn log_space_steps(client: &Client, log: &mut AppLog) {
    for step in client.take_space_steps() {
        log.write(format_args!("{step}"));
    }
}

fn apply_space_observations(
    flow: &mut CalibrationFlow,
    epoch: &mut Option<u64>,
    state: ClientState,
    observations: Vec<SpaceObservation>,
    now: Duration,
    log: &mut AppLog,
    mut write: impl FnMut(&CalibrationRecord) -> SaveWriteResult,
) -> bool {
    let mut changed = false;
    for observation in observations {
        if *epoch != Some(observation.connection_epoch) {
            flow.set_space_connection_state(false);
            flow.set_fingerprint_with_cause_at(None, observation.cause, now);
            *epoch = Some(observation.connection_epoch);
        }
        if let Some(diagnostic) = flow.observe_space_fingerprint_at(
            observation.fingerprint,
            observation.cause,
            observation.since_connection,
            observation.settled,
            now,
        ) {
            log.write(format_args!("{diagnostic}"));
        }
        // Finish each judged change before applying the next read. This keeps
        // its source fingerprint, policy action and completion context paired.
        flow.poll_origin_follow(&mut write);
        changed |= log_space_change(flow, log);
    }
    let current_epoch = state.connected.then_some(state.connection_epoch);
    if *epoch != current_epoch {
        flow.set_space_connection_state(false);
        flow.set_fingerprint_with_cause_at(None, state.fingerprint_cause, now);
        *epoch = current_epoch;
    }
    flow.set_space_connection_state(state.space_settled);
    // The atomic drain already includes the latest read. Reapplying a retained
    // snapshot could replace its cause with the first event for the same value,
    // or clear deduplication of an unavailable read between runtime polls.
    changed
}

fn log_calibration_comparison(flow: &mut CalibrationFlow, log: &mut AppLog) {
    if let Some(check) = flow.take_scale_history_map_check() {
        let count = flow.scale_history_prior().map_or(0, |prior| prior.count);
        log.write(format_args!("{}", scale_history_map_message(check, count)));
    }
    if let Some(diagnostic) = flow.take_calibration_comparison() {
        log.write(format_args!("{diagnostic}"));
    }
}

fn scale_history_map_message(
    check: openut_space::calib::ScaleHistoryMapCheck,
    count: usize,
) -> String {
    use openut_space::calib::ScaleHistoryMapReason;
    if let Some(distance) = check.returned_distance_m {
        let previous = check.hand_distance_m.map_or_else(
            || "軸の組が前のキャリブレーションと違う".into(),
            |previous| {
                format!(
                    "前のキャリブレーションとは手の位置で {:.0} mm 違う",
                    previous * 1_000.0
                )
            },
        );
        return format!(
            "倍率の履歴: {previous}が、取っておいた結果とは {:.0} mm で合うため、そのときの履歴（{count} 件）に戻す。",
            distance * 1_000.0
        );
    }
    match check.reason {
        Some(ScaleHistoryMapReason::AxisMap) => "倍率の履歴: 軸の組が前のキャリブレーションと違うため、地図が替わったとみて、この回は履歴を使わない。".into(),
        Some(ScaleHistoryMapReason::Distance) => format!("倍率の履歴: 前のキャリブレーションと手の位置で {:.0} mm 違うため、地図が替わったとみて、この回は履歴を使わない。", check.hand_distance_m.unwrap_or_default() * 1_000.0),
        None => format!("倍率の履歴: 前のキャリブレーションとの差 手の位置で {:.0} mm。", check.hand_distance_m.unwrap_or_default() * 1_000.0),
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod notice_tests {
    use std::collections::VecDeque;
    use std::num::NonZeroU32;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use openut_space::fingerprint::{SpaceChangeCause, SpaceFingerprint};
    use openut_space::{AxisMap, Calibration, Pose, Quat, Vec3};

    use crate::paths::TestDirectory;
    use crate::steamvr::client::{
        Backend, OverlayCommand, OverlayResult, SteamVrEvent, TrackedPose,
    };

    use super::*;

    struct Replay {
        fingerprint: SpaceFingerprint,
        events: VecDeque<SteamVrEvent>,
        commands: Vec<OverlayCommand>,
    }

    struct ReplayBackend(Arc<Mutex<Replay>>);

    impl Backend for ReplayBackend {
        fn connect(&mut self) -> Result<(), String> {
            Ok(())
        }
        fn disconnect(&mut self) {}
        fn poll_event(&mut self) -> Option<SteamVrEvent> {
            self.0.lock().unwrap().events.pop_front()
        }
        fn hmd_worn(&mut self) -> Option<bool> {
            Some(true)
        }
        fn raw_poses(&mut self) -> Vec<TrackedPose> {
            Vec::new()
        }
        fn fingerprint(&mut self) -> Option<SpaceFingerprint> {
            Some(self.0.lock().unwrap().fingerprint)
        }
        fn overlay(&mut self, command: OverlayCommand) -> OverlayResult {
            self.0.lock().unwrap().commands.push(command);
            Ok(None)
        }
    }

    fn fingerprint(universe: u64, x: f64) -> SpaceFingerprint {
        SpaceFingerprint::new(
            universe,
            Pose {
                position: Vec3::new(x, 0.0, 0.0),
                rotation: Quat::IDENTITY,
            },
            Some([2.5, 3.0]),
        )
        .unwrap()
    }

    fn wait_for(client: &Client, expected: SpaceFingerprint) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !client.state().connected
            || !client.state().space_settled
            || client.state().fingerprint != Some(expected)
        {
            assert!(
                Instant::now() < deadline,
                "synthetic SteamVR replay stalled"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn replayed_space_changes_keep_logs_without_creating_vr_notices() {
        let scratch = TestDirectory::new().unwrap();
        let log_path = scratch.0.join("app.log");
        let mut log = AppLog::from_file(std::fs::File::create(&log_path).unwrap());
        let config = RunConfig {
            space_origin_change: openut_space::origin_change::OriginChangePolicy::Notify,
            ..RunConfig::default()
        };
        let saved = CalibrationRecord {
            axis_map: AxisMap::IDENTITY,
            calibration: Calibration::IDENTITY,
            position_rms_m: 0.003,
            sample_count: 120,
            offset_ms: 0,
            created_at_unix_s: 100,
            fingerprint: fingerprint(1, 0.0),
        };
        let replay = Arc::new(Mutex::new(Replay {
            fingerprint: saved.fingerprint,
            events: VecDeque::new(),
            commands: Vec::new(),
        }));
        let origin = Instant::now();
        let backend = Arc::clone(&replay);
        let client = Client::start(origin, move || ReplayBackend(backend)).unwrap();
        wait_for(&client, saved.fingerprint);
        let mut runtime = CalibrationRuntime {
            origin,
            path: None,
            attempt_store: AttemptStore::new(None),
            history_path: None,
            history_enabled: false,
            pending_history_clear_at: None,
            pending_maps_clear: false,
            flow: calibration_flow(config, Some(saved)),
            client: Some(client),
            board: None,
            connection_epoch: None,
            sampling: None,
            pending_attempt: None,
            pending_buttons: Vec::new(),
            button_start_allowed: false,
            button_refresh_pending: false,
            tracker_names: Vec::new(),
            setup_invalidation: None,
            next_poll: Duration::ZERO,
            last_notice: None,
            vr_notice: Some(SteamVrNotice::for_test(Duration::from_secs(10))),
        };
        let mut pipeline = Pipeline::from_config(NonZeroU32::MIN, 0, config);
        let mut console = Vec::new();
        runtime
            .poll(&mut pipeline, Vec::new, &mut console, &mut log)
            .unwrap();
        console.clear();
        drop(log);
        let mut log = AppLog::from_file(std::fs::File::create(&log_path).unwrap());

        for (space, cause) in [
            (
                fingerprint(2, 0.0),
                SpaceChangeCause::ChaperoneUniverseHasChanged,
            ),
            (fingerprint(2, 0.2), SpaceChangeCause::StandingZeroPoseReset),
        ] {
            {
                let mut replay = replay.lock().unwrap();
                replay.fingerprint = space;
                replay.events.push_back(SteamVrEvent::SpaceChangedBy(cause));
            }
            wait_for(runtime.client.as_ref().unwrap(), space);
            // Service the real calibration runtime and its asynchronous notice
            // client repeatedly, as the runtime does while the HMD is worn.
            for _ in 0..6 {
                runtime.next_poll = Duration::ZERO;
                runtime
                    .poll(&mut pipeline, Vec::new, &mut console, &mut log)
                    .unwrap();
                thread::sleep(Duration::from_millis(10));
            }
            assert!(runtime.flow.view().needs_recalibration);
            assert_eq!(runtime.flow.active(), (saved.axis_map, saved.calibration));
        }
        assert!(replay.lock().unwrap().commands.is_empty());
        assert_eq!(
            String::from_utf8(console).unwrap(),
            "SteamVR の空間が変わりました。キャリブレーションをやり直してください。\n"
        );
        drop(log);
        let log = std::fs::read_to_string(&log_path).unwrap();
        let lines: Vec<_> = log
            .lines()
            .map(|line| line.split_once(" UTC ").unwrap().1)
            .collect();
        let observed: Vec<_> = lines
            .iter()
            .copied()
            .filter(|line| line.starts_with("SteamVR space observed: "))
            .collect();
        assert_eq!(observed.len(), 2);
        for (line, cause) in observed
            .iter()
            .zip(["ChaperoneUniverseHasChanged", "StandingZeroPoseReset"])
        {
            assert!(line.starts_with(&format!("SteamVR space observed: trigger={cause} ")));
            assert!(
                line.ends_with("origin_identity=false judged=changed")
                    || line.ends_with("origin_identity=true judged=changed")
            );
            let age = line
                .split("since_connection_s=")
                .nth(1)
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .parse::<f64>()
                .unwrap();
            assert!(age >= 10.0);
        }
        let lines: Vec<_> = lines
            .into_iter()
            .filter(|line| !line.starts_with("SteamVR space observed: "))
            .collect();
        // The existing notify policy logs only the first transition of a
        // recalibration episode; later space changes do not duplicate it.
        assert_eq!(
            lines,
            [
                "SteamVR space changed: universe_same=false origin_translation_m=0.000 origin_rotation_deg=0.000 origin_yaw_deg=0.000 play_area_changed=false calibration_age_s=before_startup trigger=ChaperoneUniverseHasChanged origin_horizontal_m=0.000 origin_vertical_m=0.000 origin_tilt_deg=0.000 action=notify",
                "SteamVR の空間が変わりました。キャリブレーションをやり直してください。",
            ]
        );
        let mut log = AppLog::from_file(std::fs::File::create(&log_path).unwrap());
        assert!(
            runtime
                .client
                .as_ref()
                .unwrap()
                .space_observations()
                .1
                .is_empty()
        );
        runtime.keep_setup_invalidation(config, &mut pipeline, &mut log);
        // No new space event follows setup. The replacement flow still needs
        // the connected client's raw evidence in order to start calibration.
        assert!(runtime.flow.start(runtime.origin.elapsed()));
        assert!(matches!(
            runtime.flow.view().status,
            CalibrationStatus::Collecting { .. }
        ));
        runtime.client.as_mut().unwrap().shutdown();
    }

    #[test]
    fn runtime_holds_startup_reads_and_keeps_saved_calibration_without_writes() {
        // Exercise both prompt polling and several reads between runtime polls.
        for batched in [false, true] {
            let scratch = TestDirectory::new().unwrap();
            let path = scratch.0.join("app.log");
            let mut log = AppLog::from_file(std::fs::File::create(&path).unwrap());
            let saved = CalibrationRecord {
                axis_map: AxisMap::IDENTITY,
                calibration: Calibration::new(0.3, Vec3::new(0.4, -0.1, 0.2), 1.07),
                position_rms_m: 0.003,
                sample_count: 120,
                offset_ms: 0,
                created_at_unix_s: 100,
                fingerprint: fingerprint(71, 0.0),
            };
            let mut transient = fingerprint(72, 0.3);
            transient.standing_origin.rotation = Quat::yaw(std::f64::consts::PI);
            transient.play_area_m = None;
            let mut stable = fingerprint(71, 0.1);
            stable.standing_origin.rotation = Quat::yaw(3.6_f64.to_radians());
            let observations: Vec<_> = [
                (transient, SpaceChangeCause::Connection, 0, false),
                (
                    stable,
                    SpaceChangeCause::ChaperoneUniverseHasChanged,
                    2,
                    false,
                ),
                (stable, SpaceChangeCause::ConnectionSettled, 10, true),
            ]
            .into_iter()
            .map(|(fingerprint, cause, seconds, settled)| SpaceObservation {
                fingerprint: Some(fingerprint),
                cause,
                settled,
                since_connection: Duration::from_secs(seconds),
                connection_epoch: 1,
            })
            .collect();
            let mut flow = calibration_flow(RunConfig::default(), Some(saved));
            let mut epoch = None;
            let mut state = ClientState::default();
            let mut changes = Vec::new();
            for batch in observations.chunks(if batched { 3 } else { 1 }) {
                let last = batch.last().unwrap();
                state = ClientState {
                    connected: true,
                    connection_epoch: 1,
                    space_settled: last.settled,
                    since_connection: Some(last.since_connection),
                    fingerprint: last.fingerprint,
                    fingerprint_cause: last.cause,
                    ..ClientState::default()
                };
                changes.push(apply_space_observations(
                    &mut flow,
                    &mut epoch,
                    state,
                    batch.to_vec(),
                    last.since_connection,
                    &mut log,
                    |_| panic!("Keep must never write calibration.json"),
                ));
                assert!(!flow.view().needs_recalibration);
                assert!(flow.usable_in_current_space());
                assert_eq!(flow.active(), (saved.axis_map, saved.calibration));
            }
            assert_eq!(
                changes,
                if batched {
                    vec![true]
                } else {
                    vec![false, false, true]
                }
            );
            assert!(!apply_space_observations(
                &mut flow,
                &mut epoch,
                state,
                Vec::new(),
                Duration::from_secs(11),
                &mut log,
                |_| panic!("repeated snapshots must not write"),
            ));
            drop(log);
            let content = std::fs::read_to_string(path).unwrap();
            let lines: Vec<_> = content
                .lines()
                .map(|line| line.split_once(" UTC ").unwrap().1)
                .collect();
            assert_eq!(lines.len(), 4);
            for (line, expected) in lines[..3].iter().zip([
                "trigger=connection since_connection_s=0.000 saved=yes universe_same=false origin_translation_m=0.300 origin_rotation_deg=180.000 origin_yaw_deg=180.000 play_area=unavailable origin_identity=false judged=held",
                "trigger=ChaperoneUniverseHasChanged since_connection_s=2.000 saved=yes universe_same=true origin_translation_m=0.100 origin_rotation_deg=3.600 origin_yaw_deg=3.600 play_area=same origin_identity=false judged=held",
                "trigger=connection_settled since_connection_s=10.000 saved=yes universe_same=true origin_translation_m=0.100 origin_rotation_deg=3.600 origin_yaw_deg=3.600 play_area=same origin_identity=false judged=changed",
            ]) {
                assert_eq!(*line, format!("SteamVR space observed: {expected}"));
            }
            assert!(lines[3].contains("trigger=connection_settled "));
            assert!(lines[3].ends_with("action=keep"));
            assert!(!content.contains("やり直してください"));
            assert!(!content.contains("universe_hash"));
            assert!(!content.contains("standing_origin"));
        }
    }

    /// Runs the notice path of the real runtime on synthetic space observations.
    struct OfflineRuntime {
        runtime: CalibrationRuntime,
        pipeline: Pipeline,
        console: Vec<u8>,
        log_path: std::path::PathBuf,
        log: AppLog,
        _scratch: TestDirectory,
    }

    impl OfflineRuntime {
        fn new(config: RunConfig, saved: CalibrationRecord) -> Self {
            let scratch = TestDirectory::new().unwrap();
            let log_path = scratch.0.join("app.log");
            let log = AppLog::from_file(std::fs::File::create(&log_path).unwrap());
            Self {
                runtime: CalibrationRuntime {
                    origin: Instant::now(),
                    path: None,
                    attempt_store: AttemptStore::new(None),
                    history_path: None,
                    history_enabled: false,
                    pending_history_clear_at: None,
                    pending_maps_clear: false,
                    flow: calibration_flow(config, Some(saved)),
                    client: None,
                    board: None,
                    connection_epoch: None,
                    sampling: None,
                    pending_attempt: None,
                    pending_buttons: Vec::new(),
                    button_start_allowed: false,
                    button_refresh_pending: false,
                    tracker_names: Vec::new(),
                    setup_invalidation: None,
                    next_poll: Duration::ZERO,
                    last_notice: None,
                    vr_notice: None,
                },
                pipeline: Pipeline::from_config(NonZeroU32::MIN, 0, config),
                console: Vec::new(),
                log_path,
                log,
                _scratch: scratch,
            }
        }

        fn observe(&mut self, fingerprint: SpaceFingerprint, cause: SpaceChangeCause, at_s: u64) {
            let settled = cause != SpaceChangeCause::Connection;
            let at = Duration::from_secs(at_s);
            let state = ClientState {
                connected: true,
                connection_epoch: 1,
                space_settled: settled,
                since_connection: Some(at),
                fingerprint: Some(fingerprint),
                fingerprint_cause: cause,
                ..ClientState::default()
            };
            apply_space_observations(
                &mut self.runtime.flow,
                &mut self.runtime.connection_epoch,
                state,
                vec![SpaceObservation {
                    fingerprint: Some(fingerprint),
                    cause,
                    settled,
                    since_connection: at,
                    connection_epoch: 1,
                }],
                at,
                &mut self.log,
                |_| panic!("Keep must never write calibration.json"),
            );
            self.poll();
        }

        fn poll(&mut self) {
            self.runtime.next_poll = Duration::ZERO;
            self.runtime
                .poll(
                    &mut self.pipeline,
                    Vec::new,
                    &mut self.console,
                    &mut self.log,
                )
                .unwrap();
        }

        fn finish(self) -> (String, String) {
            drop(self.log);
            (
                String::from_utf8(self.console).unwrap(),
                std::fs::read_to_string(&self.log_path).unwrap(),
            )
        }
    }

    #[test]
    fn a_settled_read_during_a_surviving_trial_leaves_no_recalibration_notice() {
        const NOTICE: &str =
            "SteamVR の空間が変わりました。キャリブレーションをやり直してください。";
        let saved = CalibrationRecord {
            axis_map: AxisMap::IDENTITY,
            calibration: Calibration::new(0.3, Vec3::new(0.4, -0.1, 0.2), 1.07),
            position_rms_m: 0.003,
            sample_count: 120,
            offset_ms: 0,
            created_at_unix_s: 100,
            fingerprint: fingerprint(71, 0.0),
        };
        for cancel in [true, false] {
            let mut offline = OfflineRuntime::new(RunConfig::default(), saved);
            let stable = fingerprint(71, 0.1);
            offline.observe(stable, SpaceChangeCause::Connection, 0);
            assert!(offline.runtime.flow.start(Duration::from_secs(9)));
            offline.observe(stable, SpaceChangeCause::ConnectionSettled, 10);
            assert!(offline.runtime.is_calibrating());
            assert!(offline.runtime.usable_for_current_space());
            if cancel {
                offline.runtime.flow.cancel_at(Duration::from_secs(11));
            } else {
                offline.runtime.flow.tick(Duration::from_secs(600), 200);
            }
            offline.poll();
            assert!(!offline.runtime.is_calibrating());
            assert_eq!(
                matches!(
                    offline.runtime.flow.view().status,
                    CalibrationStatus::Calibrated
                ),
                cancel
            );
            assert!(offline.runtime.usable_for_current_space());
            assert_eq!(
                offline.runtime.flow.active(),
                (saved.axis_map, saved.calibration)
            );
            let (console, log) = offline.finish();
            assert_eq!(console, "");
            assert!(!log.contains(NOTICE), "{log}");
            let judged: Vec<_> = log
                .lines()
                .filter(|line| line.contains("SteamVR space changed: "))
                .collect();
            assert_eq!(judged.len(), 1, "{log}");
            assert!(judged[0].contains("trigger=connection_settled "));
            assert!(judged[0].ends_with("action=keep"));
        }

        // The same path still reports an origin that moves during a trial.
        let mut offline = OfflineRuntime::new(RunConfig::default(), saved);
        offline.observe(fingerprint(71, 0.1), SpaceChangeCause::Connection, 0);
        assert!(offline.runtime.flow.start(Duration::from_secs(9)));
        offline.observe(
            fingerprint(71, 0.1),
            SpaceChangeCause::ConnectionSettled,
            10,
        );
        offline.observe(
            fingerprint(71, 0.3),
            SpaceChangeCause::StandingZeroPoseReset,
            11,
        );
        assert!(!offline.runtime.usable_for_current_space());
        let (console, log) = offline.finish();
        assert_eq!(console, format!("{NOTICE}\n"));
        assert_eq!(log.matches(NOTICE).count(), 1);
    }
}

#[cfg(test)]
mod scale_history_map_log_tests {
    use super::*;
    use openut_space::calib::{ScaleHistoryMapCheck, ScaleHistoryMapReason};

    #[test]
    fn setup_removes_archive_and_history_only_when_invalidation_is_retained() {
        let directory = crate::paths::TestDirectory::new().unwrap();
        let log_path = directory.0.join("app.log");
        let mut log = AppLog::from_file(std::fs::File::create(log_path).unwrap());
        let history_path = directory.0.join("calibration-history.json");
        let maps_path = directory.0.join(calib_history::MAPS_FILENAME);
        std::fs::write(&maps_path, br#"{"version":1,"maps":[]}"#).unwrap();
        let mut history = openut_space::calib::ScaleHistory::default();
        history.add(openut_space::calib::ScaleHistoryEntry {
            completed_at: "2026-12-29T00:00:00.000Z".into(),
            attempt: "attempt-synthetic.json".into(),
            scale: 1.02,
            se: 0.02,
            deviation: 0,
        });
        calib_history::write(&history_path, &history).unwrap();
        let mut flow = calibration_flow(RunConfig::default(), None);
        let mut clear_history = None;
        let mut clear_maps = false;
        load_scale_history(
            Some(&history_path),
            &mut flow,
            true,
            &mut clear_history,
            &mut clear_maps,
            &mut log,
        );
        assert!(maps_path.is_file());
        assert_eq!(flow.scale_history(), Some(&history));

        clear_maps = true;
        clear_history = Some("2026-12-30T00:00:00.000Z".into());
        load_scale_history(
            Some(&history_path),
            &mut flow,
            true,
            &mut clear_history,
            &mut clear_maps,
            &mut log,
        );
        assert!(!maps_path.exists());
        assert!(!clear_maps && clear_history.is_none());
        let stored = calib_history::read(&history_path).unwrap();
        assert!(stored.entries.is_empty());
        assert_eq!(
            stored.cleared_by,
            Some(openut_space::calib::ScaleHistoryClear::Setup)
        );
    }

    #[test]
    fn map_return_log_reports_only_distances_and_history_count() {
        let check = ScaleHistoryMapCheck {
            changed: true,
            reason: Some(ScaleHistoryMapReason::Distance),
            hand_distance_m: Some(0.33),
            returned: Some(true),
            returned_distance_m: Some(0.011),
            returned_history_slot: Some(0),
        };
        assert_eq!(
            scale_history_map_message(check, 2),
            "倍率の履歴: 前のキャリブレーションとは手の位置で 330 mm 違うが、取っておいた結果とは 11 mm で合うため、そのときの履歴（2 件）に戻す。"
        );
    }

    #[test]
    fn map_logs_contain_only_the_reason_and_hand_distance() {
        for (check, expected) in [
            (
                ScaleHistoryMapCheck {
                    changed: true,
                    reason: Some(ScaleHistoryMapReason::AxisMap),
                    hand_distance_m: None,
                    ..ScaleHistoryMapCheck::default()
                },
                "軸の組が前のキャリブレーションと違うため",
            ),
            (
                ScaleHistoryMapCheck {
                    changed: true,
                    reason: Some(ScaleHistoryMapReason::Distance),
                    hand_distance_m: Some(0.412),
                    ..ScaleHistoryMapCheck::default()
                },
                "手の位置で 412 mm 違うため",
            ),
            (
                ScaleHistoryMapCheck {
                    changed: false,
                    reason: None,
                    hand_distance_m: Some(0.009),
                    ..ScaleHistoryMapCheck::default()
                },
                "差 手の位置で 9 mm。",
            ),
        ] {
            let message = scale_history_map_message(check, 0);
            assert!(message.contains(expected));
            assert!(!message.contains("Vec3"));
            assert!(!message.contains("universe"));
        }
    }
}
