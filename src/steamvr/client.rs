//! The thread that owns the SteamVR connection.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use openut_space::Pose;
use openut_space::calib::TimedSample;
use openut_space::fingerprint::SpaceFingerprint;
use serde::{Deserialize, Serialize};

const RECONNECT_INTERVAL: Duration = Duration::from_secs(10);
const EVENT_INTERVAL: Duration = Duration::from_millis(500);
const SAMPLE_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 30);
const EVENT_CAPACITY: usize = 64;
const SAMPLE_CAPACITY: usize = 64;
const OVERLAY_CAPACITY: usize = 16;
const REJECTED_CONTROLLER_CAPACITY: usize = 32;
// OpenVR's ETrackingResult::TrackingResult_Running_OK.
pub(super) const TRACKING_RUNNING_OK: i64 = 200;

/// Safe SteamVR operations performed by a single owning thread.
pub trait Backend {
    /// A failed attempt leaves the backend disconnected.
    fn connect(&mut self) -> Result<(), String>;
    fn disconnect(&mut self);
    fn poll_event(&mut self) -> Option<SteamVrEvent>;
    fn raw_poses(&mut self) -> Vec<TrackedPose>;
    fn fingerprint(&mut self) -> Option<SpaceFingerprint>;
    fn overlay(&mut self, command: OverlayCommand) -> OverlayResult;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackedPose {
    pub device: u32,
    /// Vacant OpenVR slots have no tracked device class.
    pub class: Option<TrackedDeviceClass>,
    pub connected: bool,
    pub valid: bool,
    pub tracking_result: i64,
    pub matrix: [[f32; 4]; 3],
    pub pose: Option<Pose>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackedDeviceClass {
    Hmd,
    Controller,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PoseRejection {
    InvalidMatrix,
    InvalidTracking,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum MatrixValue {
    Number(f32),
    NonFinite(NonFiniteMatrixValue),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum NonFiniteMatrixValue {
    #[serde(rename = "NaN")]
    Nan,
    #[serde(rename = "Infinity")]
    PositiveInfinity,
    #[serde(rename = "-Infinity")]
    NegativeInfinity,
}

impl From<f32> for MatrixValue {
    fn from(value: f32) -> Self {
        if value.is_finite() {
            Self::Number(value)
        } else if value.is_nan() {
            Self::NonFinite(NonFiniteMatrixValue::Nan)
        } else if value.is_sign_negative() {
            Self::NonFinite(NonFiniteMatrixValue::NegativeInfinity)
        } else {
            Self::NonFinite(NonFiniteMatrixValue::PositiveInfinity)
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RejectedControllerPose {
    pub at_ms: u64,
    pub reason: PoseRejection,
    pub valid: bool,
    pub tracking_result: i64,
    pub matrix: [[MatrixValue; 4]; 3],
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct PoseDiagnostics {
    /// Distinct known OpenVR indices per class over the attempt.
    pub classes: BTreeMap<TrackedDeviceClass, u64>,
    /// Rejected pose slots, including vacant slots OpenVR marks disconnected.
    pub disconnected: u64,
    pub invalid_matrix: u64,
    pub unsupported_class: u64,
    pub invalid_tracking: BTreeMap<i64, u64>,
    pub queue_dropped: u64,
    pub epoch_dropped: u64,
    pub time_dropped: u64,
    pub rejected_controllers: Vec<RejectedControllerPose>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SteamVrEvent {
    Quit,
    SpaceChanged,
    Mouse(MouseEvent),
    OverlayImageFailed { handle: u64 },
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseEvent {
    pub handle: u64,
    pub kind: MouseEventKind,
    pub x: f32,
    pub y: f32,
    pub button: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseEventKind {
    Move,
    ButtonDown,
    ButtonUp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverlayHandles {
    pub dashboard: u64,
    pub thumbnail: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreatedOverlay {
    Dashboard(OverlayHandles),
    Notice(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayCommand {
    CreateDashboard {
        key: String,
        name: String,
    },
    CreateNotice {
        key: String,
        name: String,
        width_m: f32,
        transform: [[f32; 4]; 3],
    },
    SetImage {
        handle: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
    SetWidth {
        handle: u64,
        meters: f32,
    },
    SetMouseScale {
        handle: u64,
        width: f32,
        height: f32,
    },
    Show {
        handle: u64,
    },
    Hide {
        handle: u64,
    },
    Destroy {
        handle: u64,
    },
}

pub type OverlayResult = Result<Option<CreatedOverlay>, String>;

#[derive(Clone, Debug, PartialEq)]
pub enum ClientEvent {
    Connected,
    Disconnected,
    ConnectionFailed(String),
    /// Read after connecting, when first available, or after a space-change event.
    Fingerprint(Option<SpaceFingerprint>),
    Mouse(MouseEvent),
    OverlayImageFailed {
        handle: u64,
        connection_epoch: u64,
    },
}

/// Current runtime state, retained even if the notification queue is full.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClientState {
    pub connected: bool,
    /// Changes on every successful connection.
    pub connection_epoch: u64,
    pub fingerprint: Option<SpaceFingerprint>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControllerSample {
    pub device: u32,
    pub sample: TimedSample,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SampleBatch {
    pub connection_epoch: u64,
    pub hmd: Option<TimedSample>,
    pub controllers: Vec<ControllerSample>,
}

impl SampleBatch {
    pub fn pose_count(&self) -> u64 {
        u64::from(self.hmd.is_some()) + self.controllers.len() as u64
    }
}

#[derive(Default)]
struct Calibration {
    enabled: bool,
    trial: u64,
    devices: BTreeSet<(TrackedDeviceClass, u32)>,
    diagnostics: PoseDiagnostics,
}

impl Calibration {
    fn accepted_pose(&mut self, input: TrackedPose, at: Duration) -> Option<Pose> {
        if let Some(class) = input.class
            && self.devices.insert((class, input.device))
        {
            *self.diagnostics.classes.entry(class).or_default() += 1;
        }
        if !input.connected {
            self.diagnostics.disconnected += 1;
            return None;
        }
        let Some(pose) = input.pose else {
            self.diagnostics.invalid_matrix += 1;
            self.remember_controller(input, at, PoseRejection::InvalidMatrix);
            return None;
        };
        if !matches!(
            input.class,
            Some(TrackedDeviceClass::Hmd | TrackedDeviceClass::Controller)
        ) {
            self.diagnostics.unsupported_class += 1;
            return None;
        }
        if !input.valid || input.tracking_result != TRACKING_RUNNING_OK {
            *self
                .diagnostics
                .invalid_tracking
                .entry(input.tracking_result)
                .or_default() += 1;
            self.remember_controller(input, at, PoseRejection::InvalidTracking);
            return None;
        }
        Some(pose)
    }

    fn remember_controller(&mut self, input: TrackedPose, at: Duration, reason: PoseRejection) {
        if input.class == Some(TrackedDeviceClass::Controller)
            && self.diagnostics.rejected_controllers.len() < REJECTED_CONTROLLER_CAPACITY
        {
            self.diagnostics
                .rejected_controllers
                .push(RejectedControllerPose {
                    at_ms: u64::try_from(at.as_millis()).unwrap_or(u64::MAX),
                    reason,
                    valid: input.valid,
                    tracking_result: input.tracking_result,
                    matrix: input.matrix.map(|row| row.map(MatrixValue::from)),
                });
        }
    }

    fn current_batch(
        &mut self,
        sample: CalibrationBatch,
        state: ClientState,
    ) -> Option<SampleBatch> {
        if sample.trial != self.trial {
            return None;
        }
        if state.connected && sample.batch.connection_epoch == state.connection_epoch {
            Some(sample.batch)
        } else {
            self.diagnostics.epoch_dropped += sample.batch.pose_count();
            None
        }
    }
}

#[derive(Default)]
struct Control {
    stopping: AtomicBool,
    calibration: Mutex<Calibration>,
    state: Mutex<ClientState>,
}

impl Control {
    fn state(&self) -> ClientState {
        *self.state.lock().expect("SteamVR state lock")
    }

    fn set_calibration(&self, enabled: bool) {
        let mut calibration = self.calibration.lock().expect("SteamVR calibration lock");
        if enabled && !calibration.enabled {
            calibration.trial = calibration.trial.wrapping_add(1);
            calibration.devices.clear();
            calibration.diagnostics = PoseDiagnostics::default();
        }
        calibration.enabled = enabled;
    }

    fn calibration_trial(&self) -> Option<u64> {
        let calibration = self.calibration.lock().expect("SteamVR calibration lock");
        calibration.enabled.then_some(calibration.trial)
    }
}

struct OverlayRequest {
    connection_epoch: u64,
    command: OverlayCommand,
    reply: SyncSender<OverlayResult>,
}

#[cfg_attr(test, derive(Debug, PartialEq))]
struct CalibrationBatch {
    trial: u64,
    batch: SampleBatch,
}

struct Outbox {
    events: SyncSender<ClientEvent>,
    samples: SyncSender<CalibrationBatch>,
}

pub struct Client {
    control: Arc<Control>,
    commands: SyncSender<OverlayRequest>,
    events: Receiver<ClientEvent>,
    samples: Receiver<CalibrationBatch>,
    thread: Option<JoinHandle<()>>,
}

impl Client {
    /// Constructs and operates the backend on the worker. Use the same
    /// monotonic origin as the dongle reader when aligning calibration poses.
    pub fn start<B: Backend>(
        origin: Instant,
        make_backend: impl FnOnce() -> B + Send + 'static,
    ) -> io::Result<Self> {
        let control = Arc::new(Control::default());
        let worker_control = Arc::clone(&control);
        let (commands, requests) = mpsc::sync_channel(OVERLAY_CAPACITY);
        let (events_tx, events) = mpsc::sync_channel(EVENT_CAPACITY);
        let (samples_tx, samples) = mpsc::sync_channel(SAMPLE_CAPACITY);
        let thread = thread::Builder::new()
            .name("openut-steamvr".to_owned())
            .spawn(move || {
                let outbox = Outbox {
                    events: events_tx,
                    samples: samples_tx,
                };
                let mut worker = Worker::new(make_backend(), origin, Instant::now());
                while !worker_control.stopping.load(Ordering::Acquire) {
                    worker.poll(Instant::now(), Instant::now, &worker_control, &outbox);
                    for _ in 0..OVERLAY_CAPACITY {
                        if worker_control.stopping.load(Ordering::Acquire) {
                            break;
                        }
                        let Ok(request) = requests.try_recv() else {
                            break;
                        };
                        worker.overlay(request, &worker_control);
                    }
                    if worker_control.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let trial = worker_control.calibration_trial();
                    thread::park_timeout(worker.wait(Instant::now(), trial));
                }
                worker.disconnect(&worker_control);
            })?;
        Ok(Self {
            control,
            commands,
            events,
            samples,
            thread: Some(thread),
        })
    }

    /// Enables sampling for a new trial when calibration is currently disabled.
    pub fn set_calibration(&self, enabled: bool) {
        if enabled {
            self.control.set_calibration(true);
            self.wake();
        } else {
            self.end_calibration();
        }
    }

    /// Stops sampling and returns the diagnostics for this attempt.
    pub fn end_calibration(&self) -> PoseDiagnostics {
        self.finish_calibration(None)
    }

    /// Counts out-of-window controller samples still queued at the end of the trial.
    pub fn end_calibration_in(&self, window: RangeInclusive<Duration>) -> PoseDiagnostics {
        self.finish_calibration(Some(window))
    }

    fn finish_calibration(&self, window: Option<RangeInclusive<Duration>>) -> PoseDiagnostics {
        let report = {
            let mut calibration = self
                .control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            calibration.enabled = false;
            let state = self.state();
            for sample in self.samples.try_iter() {
                if let Some(batch) = calibration.current_batch(sample, state)
                    && let Some(window) = &window
                {
                    calibration.diagnostics.time_dropped += batch
                        .controllers
                        .iter()
                        .filter(|controller| !window.contains(&controller.sample.at))
                        .count() as u64;
                }
            }
            std::mem::take(&mut calibration.diagnostics)
        };
        self.wake();
        report
    }

    /// Submits without blocking and returns any unqueued command to the caller.
    /// The worker rejects any queued command whose connection has changed.
    pub fn overlay(
        &self,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        self.overlay_for_epoch(self.state().connection_epoch, command)
    }

    pub(crate) fn overlay_for_epoch(
        &self,
        connection_epoch: u64,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        let (reply, response) = mpsc::sync_channel(1);
        let request = OverlayRequest {
            connection_epoch,
            command,
            reply,
        };
        match self.commands.try_send(request) {
            Ok(()) => {
                self.wake();
                Ok(response)
            }
            Err(mpsc::TrySendError::Full(request) | mpsc::TrySendError::Disconnected(request)) => {
                Err(request.command)
            }
        }
    }

    pub fn events(&self) -> impl Iterator<Item = ClientEvent> + '_ {
        self.events.try_iter()
    }

    pub fn state(&self) -> ClientState {
        self.control.state()
    }

    /// Delivers samples from the current trial and connection. An iterator from
    /// an earlier trial stops without consuming the new trial's samples.
    /// Restart calibration collection when the connection epoch changes.
    pub fn samples(&self) -> impl Iterator<Item = SampleBatch> + '_ {
        let trial = self.control.calibration_trial();
        std::iter::from_fn(move || {
            let trial = trial?;
            let mut calibration = self
                .control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            if !calibration.enabled || calibration.trial != trial {
                return None;
            }
            self.samples
                .try_iter()
                .find_map(|sample| calibration.current_batch(sample, self.state()))
        })
    }

    pub fn shutdown(&mut self) {
        self.control.stopping.store(true, Ordering::Release);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Worker<B: Backend> {
    backend: B,
    origin: Instant,
    connected: bool,
    next_connect: Instant,
    next_event: Instant,
    next_sample: Option<(u64, Instant)>,
}

impl<B: Backend> Worker<B> {
    fn new(backend: B, origin: Instant, now: Instant) -> Self {
        Self {
            backend,
            origin,
            connected: false,
            next_connect: now,
            next_event: now,
            next_sample: None,
        }
    }

    fn poll(
        &mut self,
        now: Instant,
        clock: impl Fn() -> Instant,
        control: &Control,
        outbox: &Outbox,
    ) {
        let connecting = !self.connected;
        if connecting {
            if now < self.next_connect {
                return;
            }
            match self.backend.connect() {
                Ok(()) => {
                    self.connected = true;
                    self.next_event = clock();
                    if control.stopping.load(Ordering::Acquire) {
                        return;
                    }
                    let fingerprint = self.backend.fingerprint();
                    {
                        let mut state = control.state.lock().expect("SteamVR state lock");
                        *state = ClientState {
                            connected: true,
                            connection_epoch: state.connection_epoch.wrapping_add(1),
                            fingerprint,
                        };
                    }
                    let _ = outbox.events.try_send(ClientEvent::Connected);
                    let _ = outbox
                        .events
                        .try_send(ClientEvent::Fingerprint(fingerprint));
                }
                Err(error) => {
                    self.next_connect = clock() + RECONNECT_INTERVAL;
                    let _ = outbox.events.try_send(ClientEvent::ConnectionFailed(error));
                    return;
                }
            }
        }

        let now = clock();
        if now >= self.next_event {
            self.next_event = now + EVENT_INTERVAL;
            for _ in 0..EVENT_CAPACITY {
                if control.stopping.load(Ordering::Acquire) {
                    return;
                }
                match self.backend.poll_event() {
                    None => break,
                    Some(SteamVrEvent::Quit) => {
                        self.disconnect(control);
                        self.next_connect = clock() + RECONNECT_INTERVAL;
                        let _ = outbox.events.try_send(ClientEvent::Disconnected);
                        return;
                    }
                    Some(SteamVrEvent::SpaceChanged) => {
                        let fingerprint = self.backend.fingerprint();
                        Self::publish_fingerprint(fingerprint, control, outbox);
                    }
                    Some(SteamVrEvent::Mouse(event)) => {
                        let _ = outbox.events.try_send(ClientEvent::Mouse(event));
                    }
                    Some(SteamVrEvent::OverlayImageFailed { handle }) => {
                        let connection_epoch = control.state().connection_epoch;
                        let _ = outbox.events.try_send(ClientEvent::OverlayImageFailed {
                            handle,
                            connection_epoch,
                        });
                    }
                    Some(SteamVrEvent::Other) => {}
                }
            }
            // The HMD may report its universe only after the client connects.
            if !connecting
                && !control.stopping.load(Ordering::Acquire)
                && control.state().fingerprint.is_none()
                && let Some(fingerprint) = self.backend.fingerprint()
            {
                Self::publish_fingerprint(Some(fingerprint), control, outbox);
            }
        }
        let now = clock();
        let Some(trial) = control.calibration_trial() else {
            self.next_sample = None;
            return;
        };
        if self
            .sample_deadline(trial)
            .is_none_or(|deadline| now >= deadline)
            && !control.stopping.load(Ordering::Acquire)
        {
            self.next_sample = Some((trial, now + SAMPLE_INTERVAL));
            let poses = self.backend.raw_poses();
            let at = clock().saturating_duration_since(self.origin);
            let mut batch = SampleBatch {
                connection_epoch: control.state().connection_epoch,
                ..SampleBatch::default()
            };
            let mut calibration = control
                .calibration
                .lock()
                .expect("SteamVR calibration lock");
            if !calibration.enabled
                || calibration.trial != trial
                || control.stopping.load(Ordering::Acquire)
            {
                return;
            }
            for input in poses {
                let Some(pose) = calibration.accepted_pose(input, at) else {
                    continue;
                };
                let sample = TimedSample { at, pose };
                match input.class {
                    Some(TrackedDeviceClass::Hmd) => batch.hmd = Some(sample),
                    Some(TrackedDeviceClass::Controller) => {
                        batch.controllers.push(ControllerSample {
                            device: input.device,
                            sample,
                        })
                    }
                    _ => {}
                }
            }
            let pose_count = batch.pose_count();
            if pose_count != 0
                && outbox
                    .samples
                    .try_send(CalibrationBatch { trial, batch })
                    .is_err()
            {
                calibration.diagnostics.queue_dropped += pose_count;
            }
        }
    }

    fn sample_deadline(&self, trial: u64) -> Option<Instant> {
        self.next_sample
            .and_then(|(scheduled_trial, deadline)| (scheduled_trial == trial).then_some(deadline))
    }

    fn wait(&self, now: Instant, trial: Option<u64>) -> Duration {
        let deadline = match (self.connected, trial) {
            (false, _) => self.next_connect,
            (true, None) => self.next_event,
            (true, Some(trial)) => self
                .next_event
                .min(self.sample_deadline(trial).unwrap_or(now)),
        };
        deadline.saturating_duration_since(now)
    }

    fn publish_fingerprint(
        fingerprint: Option<SpaceFingerprint>,
        control: &Control,
        outbox: &Outbox,
    ) {
        control
            .state
            .lock()
            .expect("SteamVR state lock")
            .fingerprint = fingerprint;
        let _ = outbox
            .events
            .try_send(ClientEvent::Fingerprint(fingerprint));
    }

    fn overlay(&mut self, request: OverlayRequest, control: &Control) {
        let state = control.state();
        let result = if !state.connected {
            Err("SteamVR に接続していません。".to_owned())
        } else if request.connection_epoch != state.connection_epoch {
            Err("SteamVR の接続が変わりました。".to_owned())
        } else {
            self.backend.overlay(request.command)
        };
        let _ = request.reply.try_send(result);
    }

    fn disconnect(&mut self, control: &Control) {
        if std::mem::take(&mut self.connected) {
            self.next_sample = None;
            {
                let mut state = control.state.lock().expect("SteamVR state lock");
                state.connected = false;
                state.fingerprint = None;
            }
            self.backend.disconnect();
        }
    }
}

impl<B: Backend> Drop for Worker<B> {
    fn drop(&mut self) {
        if self.connected {
            self.backend.disconnect();
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::fake_pose_diagnostics;
