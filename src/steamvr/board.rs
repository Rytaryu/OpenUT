//! Calibration dashboard on the app's existing SteamVR client connection.

use std::collections::VecDeque;
use std::fmt;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub use crate::calib_attempt::DashboardDiagnostics;
use pixels::DashboardFont as Font;

use crate::calib_flow::{CalibrationStatus, CalibrationView};
use crate::language::Language;

use super::client::{
    Client, ClientState, CreatedOverlay, ImagePath, MouseEvent, MouseEventKind, OverlayCommand,
    OverlayHandles, OverlayResult,
};

mod layout;
mod model;
mod pixels;

#[cfg(test)]
mod tests;

const KEY: &str = "openut.calibration";
const WIDTH_M: f32 = 2.5;
const LEFT_BUTTON: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoardAction {
    Start,
    Cancel,
    RetrySave,
    Finish,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BoardError {
    FontUnavailable,
    Overlay(String),
}

impl fmt::Display for BoardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FontUnavailable => {
                f.write_str("SteamVR のオーバーレイに使う日本語書体が見つかりません。")
            }
            Self::Overlay(message) => {
                write!(f, "SteamVR のオーバーレイを表示できません。{message}")
            }
        }
    }
}

impl std::error::Error for BoardError {}

pub struct Dashboard {
    font: Font,
    overlay: BoardOverlay,
    origin: Instant,
}

impl Dashboard {
    pub fn new() -> Result<Self, BoardError> {
        let font = pixels::system_font().ok_or(BoardError::FontUnavailable)?;
        Ok(Self {
            font,
            overlay: BoardOverlay::default(),
            origin: Instant::now(),
        })
    }

    /// Polls for the previous command's reply and queues at most one new command.
    pub fn update(
        &mut self,
        client: &Client,
        state: ClientState,
        view: &CalibrationView,
    ) -> Result<(), BoardError> {
        let language = crate::language::current();
        if self.overlay.language != Some(language) {
            self.overlay.language = Some(language);
            self.overlay.pacing.force = true;
        }
        let widths = self
            .overlay
            .shown
            .map(|shown| {
                pixels::button_text_widths(
                    language,
                    &self.font,
                    shown,
                    self.overlay.shown_pre_retry,
                )
            })
            .unwrap_or([None; 2]);
        self.overlay.refresh_hover(widths);
        let pointer = self.overlay.pointer;
        self.overlay.update_at(
            self.origin.elapsed(),
            client.calibration_visible(),
            state,
            *view,
            |epoch, command| client.overlay_for_epoch(epoch, command),
            |view, pre_retry, frame, interval_ms, _hovered| match view {
                Some(view) => pixels::board_with_controls(
                    language,
                    &self.font,
                    view,
                    pre_retry,
                    frame,
                    interval_ms,
                    pixels::hovered_buttons(language, &self.font, view, pre_retry, pointer),
                ),
                None => pixels::thumbnail(),
            },
        )
    }

    /// Only the primary press on the app's current dashboard can act.
    pub fn press(&mut self, state: ClientState, event: MouseEvent) -> Option<BoardAction> {
        let language = self.overlay.language();
        let widths = self
            .overlay
            .shown
            .map(|view| {
                pixels::button_text_widths(language, &self.font, view, self.overlay.shown_pre_retry)
            })
            .unwrap_or([None; 2]);
        self.overlay
            .press_at(self.origin.elapsed(), state, event, widths)
    }

    /// Drains this run's dashboard measurements after its final image has settled.
    pub fn take_diagnostics(&mut self) -> DashboardDiagnostics {
        self.overlay.take_diagnostics()
    }

    /// Reports only the first successful Saving image reply in each save phase.
    pub fn take_saving_shown(&mut self, at: Duration) -> Option<Duration> {
        self.overlay.take_saving_shown(at)
    }

    /// A terminal image has been acknowledged, or the overlay cannot display it.
    #[cfg(windows)]
    pub(crate) fn uploads_settled(&self, view: CalibrationView) -> bool {
        self.overlay.uploads_settled(view)
    }

    pub fn shutdown(&mut self, client: &Client) {
        if let (Some(epoch), Some(handles)) = (self.overlay.epoch, self.overlay.handles) {
            let _ = client.overlay_for_epoch(
                epoch,
                OverlayCommand::Destroy {
                    handle: handles.dashboard,
                },
            );
        }
        self.overlay = BoardOverlay::default();
        // The client also owns any dashboard still being created or destroyed.
    }
}

#[derive(Default)]
struct BoardOverlay {
    language: Option<Language>,
    epoch: Option<u64>,
    handles: Option<OverlayHandles>,
    stage: Stage,
    pending: Option<Receiver<OverlayResult>>,
    shown: Option<CalibrationView>,
    saving_phase: bool,
    saving_acknowledged: bool,
    saving_reply: bool,
    observed: Option<CalibrationView>,
    required: VecDeque<CalibrationView>,
    pacing: RedrawSchedule,
    diagnostics: Measurements,
    diagnostics_generation: u64,
    pending_diagnostics_generation: Option<u64>,
    log_window: Measurements,
    logged_at: Option<Duration>,
    saving_generation: u64,
    pending_saving_generation: Option<u64>,
    hovered: [bool; 2],
    pre_retry: bool,
    shown_pre_retry: bool,
    pending_pre_retry: bool,
    pointer: Option<(f32, f32)>,
}

const MAX_DIAGNOSTIC_SAMPLES: usize = 512;

#[derive(Default)]
struct Samples {
    count: u64,
    values: VecDeque<Duration>,
    max: Duration,
}

impl Samples {
    fn record(&mut self, elapsed: Duration) {
        self.count = self.count.saturating_add(1);
        self.max = self.max.max(elapsed);
        if self.values.len() == MAX_DIAGNOSTIC_SAMPLES {
            self.values.pop_front();
        }
        self.values.push_back(elapsed);
    }

    fn median_ms(&self) -> f64 {
        let mut values: Vec<_> = self
            .values
            .iter()
            .map(|value| value.as_secs_f64() * 1_000.0)
            .collect();
        values.sort_by(f64::total_cmp);
        match values.len() {
            0 => 0.0,
            length if length % 2 == 0 => (values[length / 2 - 1] + values[length / 2]) / 2.0,
            length => values[length / 2],
        }
    }
}

#[derive(Default)]
struct Measurements {
    draws: Samples,
    uploads: Samples,
    texture_uploads: u64,
    raw_uploads: u64,
    lowered: bool,
}

impl Measurements {
    fn uploaded(&mut self, elapsed: Duration, path: ImagePath) {
        self.uploads.record(elapsed);
        let count = match path {
            ImagePath::Texture => &mut self.texture_uploads,
            ImagePath::Raw => &mut self.raw_uploads,
        };
        *count = count.saturating_add(1);
    }

    fn take(&mut self) -> DashboardDiagnostics {
        let value = std::mem::take(self);
        DashboardDiagnostics {
            draws: value.draws.count,
            uploads: value.uploads.count,
            texture_uploads: value.texture_uploads,
            raw_uploads: value.raw_uploads,
            upload_median_ms: value.uploads.median_ms(),
            upload_max_ms: value.uploads.max.as_secs_f64() * 1_000.0,
            draw_median_ms: value.draws.median_ms(),
            draw_max_ms: value.draws.max.as_secs_f64() * 1_000.0,
            lowered: value.lowered,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum RefreshRate {
    #[default]
    Ten,
    Five,
    Still,
}

impl RefreshRate {
    fn interval_ms(self) -> u64 {
        match self {
            Self::Ten => 100,
            Self::Five => 200,
            Self::Still => 0,
        }
    }

    fn minimum_interval(self) -> Duration {
        Duration::from_millis(match self {
            Self::Ten => 100,
            Self::Five | Self::Still => 200,
        })
    }
}

#[derive(Default)]
struct RedrawSchedule {
    rate: RefreshRate,
    upload_samples: VecDeque<Duration>,
    visible: bool,
    moving: bool,
    force: bool,
    frame: u64,
    next_frame: Option<Duration>,
    last_image: Option<Duration>,
}

impl RedrawSchedule {
    fn observe(&mut self, visible: bool, moving: bool) {
        if !visible {
            self.visible = false;
            self.moving = false;
            self.force = false;
            self.next_frame = None;
            return;
        }
        if !self.visible {
            self.last_image = None;
            self.force = true;
            self.frame = 0;
            self.next_frame = None;
        } else if self.moving != moving {
            self.force = true;
            self.frame = 0;
            self.next_frame = None;
        }
        self.visible = true;
        self.moving = moving;
    }

    fn due(&self, now: Duration, changed: bool) -> bool {
        if !self.visible {
            return false;
        }
        if self.moving
            && self.rate != RefreshRate::Still
            && let Some(next) = self.next_frame
        {
            return now >= next;
        }
        self.last_image
            .is_none_or(|last| now >= last.saturating_add(self.rate.minimum_interval()))
            && (self.force || changed || (self.moving && self.rate != RefreshRate::Still))
    }

    fn frame_for(&self, now: Duration) -> u64 {
        if self.moving
            && self.rate != RefreshRate::Still
            && let Some(next) = self.next_frame.filter(|next| now >= *next)
        {
            let ticks =
                now.saturating_sub(next).as_millis() / u128::from(self.rate.interval_ms()) + 1;
            self.frame
                .saturating_add(u64::try_from(ticks).unwrap_or(u64::MAX))
        } else {
            self.frame
        }
    }

    fn sent(&mut self, now: Duration, frame: u64) {
        self.last_image = Some(now);
        self.frame = frame;
        self.force = false;
        self.next_frame = if self.moving && self.rate != RefreshRate::Still {
            let interval = self.rate.minimum_interval();
            let remaining = self.next_frame.map_or(interval, |next| {
                // The remainder is below one 100/200 ms interval, so it fits u64.
                let remainder = now.saturating_sub(next).as_nanos() % interval.as_nanos();
                interval.saturating_sub(Duration::from_nanos(remainder as u64))
            });
            Some(now.saturating_add(remaining))
        } else {
            None
        };
    }

    fn uploaded(&mut self, elapsed: Duration) -> Option<f64> {
        if self.upload_samples.len() == 10 {
            self.upload_samples.pop_front();
        }
        self.upload_samples.push_back(elapsed);
        if self.upload_samples.len() < 10 {
            return None;
        }
        let mut values: Vec<_> = self.upload_samples.iter().copied().collect();
        values.sort_unstable();
        let median_ms = (values[4].as_secs_f64() + values[5].as_secs_f64()) * 500.0;
        if median_ms <= 15.0 {
            return None;
        }
        self.rate = match self.rate {
            RefreshRate::Ten => RefreshRate::Five,
            RefreshRate::Five => RefreshRate::Still,
            RefreshRate::Still => return None,
        };
        // New performance measurements must come entirely from the reduced rate.
        self.upload_samples.clear();
        self.frame = 0;
        self.force = true;
        self.next_frame = None;
        Some(median_ms)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Milestone {
    Fit,
    Saving,
    Finished,
}

impl Milestone {
    fn for_view(view: CalibrationView) -> Option<Self> {
        match view.status {
            CalibrationStatus::Collecting { progress: 99, .. } => Some(Self::Fit),
            CalibrationStatus::Saving => Some(Self::Saving),
            CalibrationStatus::Completed { .. } | CalibrationStatus::Failed(_) => {
                Some(Self::Finished)
            }
            _ => None,
        }
    }
}

#[derive(Default, Clone, Copy)]
enum Stage {
    #[default]
    Create,
    Width,
    Mouse,
    Thumbnail,
    Ready,
    Paint(CalibrationView),
    Unavailable,
}

impl BoardOverlay {
    fn language(&self) -> Language {
        self.language.unwrap_or(Language::Ja)
    }

    fn take_diagnostics(&mut self) -> DashboardDiagnostics {
        self.diagnostics_generation = self.diagnostics_generation.wrapping_add(1);
        self.diagnostics.take()
    }

    fn take_saving_shown(&mut self, at: Duration) -> Option<Duration> {
        std::mem::take(&mut self.saving_reply).then_some(at)
    }

    fn remember_required(&mut self, view: CalibrationView) {
        let new_attempt = matches!(view.status, CalibrationStatus::Collecting { .. })
            && self.observed.is_some_and(|previous| {
                !matches!(previous.status, CalibrationStatus::Collecting { .. })
            });
        if new_attempt || matches!(view.status, CalibrationStatus::Needed) {
            self.required.clear();
        }
        self.observed = Some(view);
        let Some(kind) = Milestone::for_view(view) else {
            return;
        };
        if self
            .shown
            .is_some_and(|shown| pixels::same_content(self.language(), shown, view))
            || matches!(self.stage, Stage::Paint(pending) if pixels::same_content(self.language(), pending, view))
        {
            return;
        }
        if let Some(queued) = self
            .required
            .iter_mut()
            .find(|queued| Milestone::for_view(**queued) == Some(kind))
        {
            *queued = view;
        } else {
            // One entry per milestone: progress frames can never grow this queue.
            self.required.push_back(view);
        }
    }

    fn uploads_settled(&self, view: CalibrationView) -> bool {
        self.pending.is_none()
            && (self.epoch.is_none()
                || !self.pacing.visible
                || matches!(self.stage, Stage::Unavailable)
                || self.shown.is_some_and(|shown| {
                    pixels::same_screen(
                        self.language(),
                        shown,
                        self.shown_pre_retry,
                        view,
                        self.pre_retry,
                    )
                }))
    }

    fn update_at(
        &mut self,
        now: Duration,
        visible: bool,
        state: ClientState,
        view: CalibrationView,
        mut submit: impl FnMut(u64, OverlayCommand) -> Result<Receiver<OverlayResult>, OverlayCommand>,
        draw: impl FnOnce(Option<CalibrationView>, bool, u64, u64, [bool; 2]) -> Vec<u8>,
    ) -> Result<(), BoardError> {
        let epoch = state.connected.then_some(state.connection_epoch);
        if self.epoch != epoch {
            self.log_statistics();
            let diagnostics = std::mem::take(&mut self.diagnostics);
            let diagnostics_generation = self.diagnostics_generation;
            *self = Self {
                language: self.language,
                epoch,
                diagnostics,
                diagnostics_generation,
                ..Self::default()
            };
        }
        let Some(epoch) = epoch else {
            return Ok(());
        };
        let was_visible = self.pacing.visible;
        if !visible || !matches!(view.status, CalibrationStatus::Calibrated) {
            self.pre_retry = false;
        }
        let moving = view
            .devices
            .controllers
            .iter()
            .chain(view.devices.trackers.iter().flatten())
            .any(|device| device.moving);
        self.pacing.observe(visible, moving);
        if !visible {
            self.hovered = [false; 2];
            self.pointer = None;
        }
        let saving = matches!(view.status, CalibrationStatus::Saving);
        if saving && !self.saving_phase {
            self.saving_generation = self.saving_generation.wrapping_add(1);
            self.saving_acknowledged = false;
            self.saving_reply = false;
        }
        self.saving_phase = saving;
        if visible && was_visible {
            self.remember_required(view);
        } else {
            // Reopening shows the current state, never obsolete hidden milestones.
            self.required.clear();
            self.observed = Some(view);
        }
        if let Some(reply) = self.pending.as_ref() {
            let result = match reply.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    Err("SteamVR から応答を受け取れませんでした。".into())
                }
            };
            self.pending = None;
            if let Err(error) = self.acknowledge(now, result) {
                self.stage = Stage::Unavailable;
                self.remove_overlay(epoch, &mut submit);
                return Err(error);
            }
        }
        if self
            .logged_at
            .is_some_and(|last| now >= last.saturating_add(Duration::from_secs(10)))
        {
            self.log_statistics();
            self.logged_at = Some(now);
        }
        if matches!(self.stage, Stage::Unavailable) {
            self.remove_overlay(epoch, &mut submit);
            return Ok(());
        }
        if matches!(self.stage, Stage::Ready | Stage::Paint(_)) {
            if !visible {
                self.stage = Stage::Ready;
                return Ok(());
            }
            let view = self.required.front().copied().unwrap_or(view);
            let changed = self.shown.is_none_or(|shown| {
                !pixels::same_screen(
                    self.language(),
                    shown,
                    self.shown_pre_retry,
                    view,
                    self.pre_retry,
                )
            });
            self.stage = if self.pacing.due(now, changed) {
                Stage::Paint(view)
            } else {
                Stage::Ready
            };
        }
        let frame = self.pacing.frame_for(now);
        let interval_ms = self.pacing.rate.interval_ms();
        let command = match (self.stage, self.handles) {
            (Stage::Create, _) => OverlayCommand::CreateDashboard {
                key: KEY.into(),
                name: "OpenUT".into(),
            },
            (Stage::Width, Some(handles)) => OverlayCommand::SetWidth {
                handle: handles.dashboard,
                meters: WIDTH_M,
            },
            (Stage::Mouse, Some(handles)) => OverlayCommand::SetMouseScale {
                handle: handles.dashboard,
                width: pixels::WIDTH as f32,
                height: pixels::HEIGHT as f32,
            },
            (Stage::Thumbnail, Some(handles)) => OverlayCommand::SetImage {
                handle: handles.thumbnail,
                width: pixels::THUMBNAIL,
                height: pixels::THUMBNAIL,
                rgba: draw(None, false, 0, 0, [false; 2]),
            },
            (Stage::Paint(rendered), Some(handles)) => {
                let started = Instant::now();
                self.pending_pre_retry =
                    self.pre_retry && matches!(rendered.status, CalibrationStatus::Calibrated);
                let rgba = draw(
                    Some(rendered),
                    self.pending_pre_retry,
                    frame,
                    interval_ms,
                    self.hovered,
                );
                let elapsed = started.elapsed();
                self.diagnostics.draws.record(elapsed);
                self.log_window.draws.record(elapsed);
                self.logged_at.get_or_insert(now);
                OverlayCommand::SetTextureImage {
                    handle: handles.dashboard,
                    width: pixels::WIDTH,
                    height: pixels::HEIGHT,
                    rgba,
                }
            }
            _ => return Ok(()),
        };
        self.pending = submit(epoch, command).ok();
        if self.pending.is_some() && matches!(self.stage, Stage::Paint(_)) {
            self.pacing.sent(now, frame);
            self.pending_diagnostics_generation = Some(self.diagnostics_generation);
            self.pending_saving_generation = matches!(
                self.stage,
                Stage::Paint(CalibrationView {
                    status: CalibrationStatus::Saving,
                    ..
                })
            )
            .then_some(self.saving_generation);
        }
        Ok(())
    }

    fn acknowledge(&mut self, _now: Duration, result: OverlayResult) -> Result<(), BoardError> {
        let response = result.map_err(BoardError::Overlay)?;
        self.stage = match self.stage {
            Stage::Create => {
                let Some(CreatedOverlay::Dashboard(handles)) = response else {
                    return Err(BoardError::Overlay(
                        "SteamVRにオーバーレイを作れませんでした。".into(),
                    ));
                };
                self.handles = Some(handles);
                self.pre_retry = false;
                self.shown_pre_retry = false;
                Stage::Width
            }
            Stage::Width => Stage::Mouse,
            Stage::Mouse => Stage::Thumbnail,
            Stage::Thumbnail => Stage::Ready,
            Stage::Paint(view) => {
                self.shown = Some(view);
                self.shown_pre_retry = self.pending_pre_retry;
                if let Some(CreatedOverlay::ImageUploaded { elapsed, path }) = response {
                    if self.pending_diagnostics_generation == Some(self.diagnostics_generation) {
                        self.diagnostics.uploaded(elapsed, path);
                    }
                    self.log_window.uploaded(elapsed, path);
                    if let Some(median_ms) = self.pacing.uploaded(elapsed) {
                        self.diagnostics.lowered = true;
                        self.log_window.lowered = true;
                        log_degradation(median_ms, self.pacing.rate.interval_ms());
                    }
                }
                if matches!(view.status, CalibrationStatus::Saving)
                    && !self.saving_acknowledged
                    && self.pending_saving_generation == Some(self.saving_generation)
                {
                    self.saving_acknowledged = true;
                    self.saving_reply = true;
                }
                if self
                    .required
                    .front()
                    .is_some_and(|queued| pixels::same_content(self.language(), *queued, view))
                {
                    self.required.pop_front();
                }
                Stage::Ready
            }
            stage => stage,
        };
        Ok(())
    }

    fn remove_overlay(
        &mut self,
        epoch: u64,
        submit: &mut impl FnMut(u64, OverlayCommand) -> Result<Receiver<OverlayResult>, OverlayCommand>,
    ) {
        self.shown = None;
        self.pre_retry = false;
        self.shown_pre_retry = false;
        if let Some(handles) = self.handles
            && submit(
                epoch,
                OverlayCommand::Destroy {
                    handle: handles.dashboard,
                },
            )
            .is_ok()
        {
            self.handles = None;
        }
    }

    fn log_statistics(&mut self) {
        let statistics = self.log_window.take();
        let text = statistics_text(&statistics);
        #[cfg(windows)]
        if statistics.draws != 0 || statistics.uploads != 0 {
            crate::run::AppLog::open().write(format_args!("{text}"));
        }
        #[cfg(not(windows))]
        let _ = text;
    }

    fn button_rects(&self, widths: [Option<f32>; 2]) -> [Option<layout::Rect>; 2] {
        let Some(view) = self.shown else {
            return [None; 2];
        };
        let screen = model::screen_for(self.language(), view, self.shown_pre_retry);
        std::array::from_fn(|index| {
            [screen.button, screen.side][index]
                .zip(widths[index])
                .map(|(button, width)| layout::control_rect(width, button.filled, index == 1))
        })
    }

    fn refresh_hover(&mut self, widths: [Option<f32>; 2]) {
        let hovered = self.button_rects(widths).map(|rect| {
            self.pacing.visible
                && self
                    .pointer
                    .is_some_and(|(x, y)| rect.is_some_and(|rect| rect.contains(x, y)))
        });
        if self.hovered != hovered {
            self.hovered = hovered;
            self.pacing.force = true;
        }
    }

    #[cfg(test)]
    fn press(
        &mut self,
        state: ClientState,
        event: MouseEvent,
        label_width: Option<f32>,
    ) -> Option<BoardAction> {
        self.press_at(Duration::ZERO, state, event, [label_width; 2])
    }

    fn press_at(
        &mut self,
        _now: Duration,
        state: ClientState,
        event: MouseEvent,
        widths: [Option<f32>; 2],
    ) -> Option<BoardAction> {
        let owns_handle = self
            .handles
            .is_some_and(|handles| handles.dashboard == event.handle);
        let owns_event =
            state.connected && self.epoch == Some(state.connection_epoch) && owns_handle;
        let point = (event.x, pixels::HEIGHT as f32 - event.y);
        if owns_event {
            self.pointer = (event.kind != MouseEventKind::Leave).then_some(point);
            self.refresh_hover(widths);
        }
        if !owns_event
            || event.kind != MouseEventKind::ButtonDown
            || event.button != LEFT_BUTTON
            || !self.pacing.visible
        {
            return None;
        }
        if self.pre_retry != self.shown_pre_retry {
            // A local Back/reset must not leave the old Start usable while its replacement uploads.
            return None;
        }
        let index = self
            .button_rects(widths)
            .iter()
            .position(|rect| rect.is_some_and(|rect| rect.contains(point.0, point.1)))?;
        let view = self.shown?;
        let screen = model::screen_for(self.language(), view, self.shown_pre_retry);
        let button = [screen.button, screen.side][index]?;
        match button.action {
            model::ButtonAction::Start => Some(BoardAction::Start),
            model::ButtonAction::Cancel => Some(BoardAction::Cancel),
            model::ButtonAction::RetrySave => Some(BoardAction::RetrySave),
            model::ButtonAction::Finish => Some(BoardAction::Finish),
            model::ButtonAction::Retry | model::ButtonAction::Back => {
                self.pre_retry = button.action == model::ButtonAction::Retry
                    && self
                        .observed
                        .is_some_and(|view| matches!(view.status, CalibrationStatus::Calibrated));
                self.pacing.force = true;
                None
            }
        }
    }
}

fn statistics_text(statistics: &DashboardDiagnostics) -> String {
    format!(
        "calibration dashboard draws={} uploads={} texture_uploads={} raw_uploads={} upload_median_ms={:.3} upload_max_ms={:.3} draw_median_ms={:.3} draw_max_ms={:.3}",
        statistics.draws,
        statistics.uploads,
        statistics.texture_uploads,
        statistics.raw_uploads,
        statistics.upload_median_ms,
        statistics.upload_max_ms,
        statistics.draw_median_ms,
        statistics.draw_max_ms,
    )
}

fn log_degradation(median_ms: f64, interval_ms: u64) {
    #[cfg(windows)]
    crate::run::AppLog::open().write(format_args!(
        "calibration dashboard upload_median_ms={median_ms:.3} interval_ms={interval_ms}"
    ));
    #[cfg(not(windows))]
    let _ = (median_ms, interval_ms);
}
