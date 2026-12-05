//! Connect the tracker runtime to its shadow or physical send queue on the main thread.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
#[cfg(feature = "unverified-commands")]
use std::sync::atomic::AtomicBool;

#[cfg(feature = "unverified-commands")]
use openut_command::{CameraRate, Report};
#[cfg(feature = "unverified-commands")]
use openut_runtime::pairing::PairingInput;
use openut_runtime::power::PowerSend;
#[cfg(feature = "unverified-commands")]
use openut_runtime::setup::SetupConnection;
use openut_runtime::setup::SetupSend;
#[cfg(feature = "unverified-commands")]
use openut_runtime::wake::{Wake, WakeConfig, WakeFacts, WakeInput, WakeLog, WakeOutput};
use openut_runtime::{
    Current, DropReason, Output, Send, SendKind, SendOutcome, SendReason, Validity,
};

use crate::dongle_send::queue::{Mode, PrepareError, QueuePoll, SendLog, SendResult};
use crate::dongle_send::{SendGate, SendQueue, SendSeq, SendWorker};
use crate::hub_camera_rate::CameraRate as SelectedCameraRate;

use super::TrialScope;
use super::display::input::TrackerEvents;
use super::frequency::FrequencySettings;
#[cfg(feature = "unverified-commands")]
use super::send_safety::StopNotice;

pub(super) trait SetupSender {
    #[cfg(feature = "unverified-commands")]
    fn blocks_rewake(&self) -> bool {
        false
    }

    fn take_sends(&mut self) -> Vec<SetupSend>;

    #[cfg(feature = "unverified-commands")]
    fn is_current(&self, send: SetupSend) -> bool;

    #[cfg(feature = "unverified-commands")]
    fn assemble(
        &self,
        send: SetupSend,
        tracker: &TrackerEvents,
        country: [u8; 2],
    ) -> Result<Vec<Report>, DropReason>;

    fn outcome(&mut self, at_ms: u64, seq: openut_runtime::SendSeq, outcome: SendOutcome);
}

pub(super) trait PowerSender {
    fn take_sends(&mut self) -> Vec<PowerSend>;

    #[cfg(feature = "unverified-commands")]
    fn is_current(&self, send: PowerSend) -> bool;

    #[cfg(feature = "unverified-commands")]
    fn assemble(&self, send: PowerSend, tracker: &TrackerEvents)
    -> Result<Vec<Report>, DropReason>;

    fn outcome(&mut self, at_ms: u64, send: PowerSend, outcome: SendOutcome);
}

pub(super) struct K4Transport {
    gate: Arc<SendGate>,
    queue: SendQueue,
    worker: Option<SendWorker>,
    #[cfg(feature = "unverified-commands")]
    worker_closed: Option<Arc<AtomicBool>>,
    in_flight: Option<SendSeq>,
    #[cfg(feature = "unverified-commands")]
    exiting: bool,
    #[cfg(feature = "unverified-commands")]
    allow_exit_power: bool,
    #[cfg(feature = "unverified-commands")]
    preparing_power_exit: bool,
    #[cfg(feature = "unverified-commands")]
    setup_in_flight: Option<SetupSend>,
    mode: Mode,
    frequency: Option<FrequencySettings>,
    camera_rates: BTreeMap<u64, SelectedCameraRate>,
    #[cfg(feature = "unverified-commands")]
    camera_rate: CameraRate,
    #[cfg(feature = "unverified-commands")]
    wifi_country: [u8; 2],
    #[cfg(feature = "unverified-commands")]
    wake: Option<Wake>,
    #[cfg(feature = "unverified-commands")]
    wake_capture_us: Option<u64>,
    #[cfg(feature = "unverified-commands")]
    wake_logs: Vec<WakeLog>,
    #[cfg(feature = "unverified-commands")]
    wake_unpairs: [Option<u64>; openut_runtime::Slot::COUNT],
    #[cfg(feature = "unverified-commands")]
    wake_observed: Current,
}

impl K4Transport {
    pub(super) fn shadow(gap_ms: u64, current: Current, scope: TrialScope) -> Self {
        Self {
            gate: Arc::new(SendGate::new(current)),
            queue: SendQueue::new(gap_ms, Mode::Shadow, scope),
            worker: None,
            #[cfg(feature = "unverified-commands")]
            worker_closed: None,
            in_flight: None,
            #[cfg(feature = "unverified-commands")]
            exiting: false,
            #[cfg(feature = "unverified-commands")]
            allow_exit_power: false,
            #[cfg(feature = "unverified-commands")]
            preparing_power_exit: false,
            #[cfg(feature = "unverified-commands")]
            setup_in_flight: None,
            mode: Mode::Shadow,
            frequency: None,
            camera_rates: BTreeMap::new(),
            #[cfg(feature = "unverified-commands")]
            camera_rate: CameraRate::Hz60,
            #[cfg(feature = "unverified-commands")]
            wifi_country: *b"FR",
            #[cfg(feature = "unverified-commands")]
            wake: None,
            #[cfg(feature = "unverified-commands")]
            wake_capture_us: None,
            #[cfg(feature = "unverified-commands")]
            wake_logs: Vec::new(),
            #[cfg(feature = "unverified-commands")]
            wake_unpairs: [None; openut_runtime::Slot::COUNT],
            #[cfg(feature = "unverified-commands")]
            wake_observed: current,
        }
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn with_worker(
        gap_ms: u64,
        gate: Arc<SendGate>,
        worker: SendWorker,
        camera_rate: CameraRate,
        wifi_country: [u8; 2],
        scope: TrialScope,
    ) -> Self {
        let worker_closed = Some(worker.closed_signal());
        Self {
            gate,
            queue: SendQueue::new(gap_ms, Mode::Device, scope),
            worker: Some(worker),
            worker_closed,
            in_flight: None,
            exiting: false,
            allow_exit_power: false,
            preparing_power_exit: false,
            setup_in_flight: None,
            mode: Mode::Device,
            frequency: None,
            camera_rates: BTreeMap::new(),
            camera_rate,
            wifi_country,
            wake: None,
            wake_capture_us: None,
            wake_logs: Vec::new(),
            wake_unpairs: [None; openut_runtime::Slot::COUNT],
            wake_observed: Current::default(),
        }
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn with_wake(mut self, opened_ms: u64, config: WakeConfig) -> Self {
        if self.active() && self.wake.is_none() {
            self.wake = Some(Wake::new(config, opened_ms));
        }
        self
    }

    pub(super) fn wake_view(&self) -> openut_runtime::wake::WakeView {
        #[cfg(feature = "unverified-commands")]
        {
            self.wake.as_ref().map_or_else(Default::default, Wake::view)
        }
        #[cfg(not(feature = "unverified-commands"))]
        {
            Default::default()
        }
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn with_rewake(mut self, enabled: bool) -> Self {
        self.wake = self.wake.take().map(|wake| wake.with_rewake(enabled));
        self
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn note_unpair(&mut self, at_ms: u64, slot: openut_runtime::Slot) {
        self.wake_unpairs[slot.index()] = Some(at_ms);
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn take_wake_logs(&mut self) -> Vec<WakeLog> {
        std::mem::take(&mut self.wake_logs)
    }

    #[cfg(all(feature = "unverified-commands", any(windows, test)))]
    pub(super) fn observe_wake_capture(&mut self, captured_through_us: u64) {
        self.wake_capture_us = Some(captured_through_us);
    }

    #[cfg(feature = "unverified-commands")]
    fn wake_facts(&self, tracker: &TrackerEvents) -> WakeFacts {
        WakeFacts {
            current: tracker.current(),
            unpairing: tracker.pairing_operations().1,
            permitted: self.active() && !self.exiting,
        }
    }

    #[cfg(feature = "unverified-commands")]
    fn wake_input(
        &mut self,
        at_ms: u64,
        input: WakeInput,
        tracker: &TrackerEvents,
    ) -> Vec<SendResult> {
        let facts = self.wake_facts(tracker);
        let outputs = self
            .wake
            .as_mut()
            .map(|wake| wake.apply(at_ms, input, facts))
            .unwrap_or_default();
        let mut results = Vec::new();
        for output in outputs {
            match output {
                WakeOutput::Send(intent) => {
                    results.extend(self.queue.enqueue(intent.into(), at_ms))
                }
                WakeOutput::Log(row) => self.wake_logs.push(row),
            }
        }
        results
    }

    pub(super) fn with_frequency(mut self, frequency: FrequencySettings) -> Self {
        self.frequency = Some(frequency);
        self
    }

    pub(super) fn active(&self) -> bool {
        self.worker.is_some() && !self.queue.is_stopped()
    }

    /// Preserve close confirmation while refusing any other new device report.
    #[cfg(feature = "unverified-commands")]
    pub(super) fn begin_exit(&mut self) {
        self.exiting = true;
        self.allow_exit_power = false;
        self.preparing_power_exit = false;
    }

    /// Admission close may pass queued power requests; those requests resume at T0.
    #[cfg(feature = "unverified-commands")]
    pub(super) fn prepare_power_exit(&mut self) {
        self.exiting = true;
        self.allow_exit_power = false;
        self.preparing_power_exit = true;
    }

    /// Power-off is the one explicit exit action allowed beyond admission close.
    #[cfg(feature = "unverified-commands")]
    pub(super) fn begin_power_exit(&mut self) {
        self.exiting = true;
        self.allow_exit_power = true;
        self.preparing_power_exit = false;
    }

    /// Retain the completion signal even after stopping has dropped the worker.
    #[cfg(feature = "unverified-commands")]
    pub(super) fn closed_signal(&self) -> Option<Arc<AtomicBool>> {
        self.worker_closed.clone()
    }

    pub(super) fn needs_tick(&self) -> bool {
        self.in_flight.is_some() || self.queue.has_work()
    }

    #[cfg(all(windows, feature = "unverified-commands"))]
    pub(super) fn safety_gate(&self) -> Arc<SendGate> {
        Arc::clone(&self.gate)
    }

    /// Publish facts from the current input before consuming a receipt or attempting a handoff.
    #[cfg(any(test, not(feature = "unverified-commands")))]
    pub(super) fn step(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
    ) -> Vec<Output> {
        #[cfg(all(test, feature = "unverified-commands"))]
        self.observe_wake_capture(at_ms.saturating_mul(1_000));
        self.step_inner(at_ms, unix_s, tracker, outputs, None, None)
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    fn step_with_capture(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
        captured_through_us: Option<u64>,
    ) -> Vec<Output> {
        if let Some(us) = captured_through_us {
            self.observe_wake_capture(us);
        }
        self.step_inner(at_ms, unix_s, tracker, outputs, None, None)
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn step_with_operations(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
        setup: Option<&mut dyn SetupSender>,
        power: Option<&mut dyn PowerSender>,
    ) -> Vec<Output> {
        self.step_inner(at_ms, unix_s, tracker, outputs, setup, power)
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn step_with_setup(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
        setup: &mut impl SetupSender,
    ) -> Vec<Output> {
        self.step_inner(at_ms, unix_s, tracker, outputs, Some(setup), None)
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn step_with_power(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
        power: &mut impl PowerSender,
    ) -> Vec<Output> {
        self.step_inner(at_ms, unix_s, tracker, outputs, None, Some(power))
    }

    fn step_inner(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
        mut setup: Option<&mut dyn SetupSender>,
        mut power: Option<&mut dyn PowerSender>,
    ) -> Vec<Output> {
        if let Some(frequency) = &self.frequency {
            frequency.observe_connections(tracker.current().connections);
        }
        let was_active = self.active();
        #[cfg(feature = "unverified-commands")]
        if let Some(intent) = self.setup_in_flight
            && !setup.as_deref().is_some_and(|s| s.is_current(intent))
        {
            match self.gate.set_setup_permit(None) {
                Ok(applied) if !applied.was_stopped => {
                    if let Some(started) = applied.started {
                        self.queue.record_started_before_change(
                            started,
                            DropReason::Stopped,
                            at_ms,
                        );
                    }
                }
                Ok(_) => {}
                Err(_) => self.stop_inner(at_ms, tracker, &mut setup, &mut power),
            }
            self.setup_in_flight = None;
        }
        let mut display = Vec::new();
        let mut results = self
            .queue
            .publish(&self.gate, tracker.current(), false, at_ms);
        #[cfg(feature = "unverified-commands")]
        {
            if self.allow_exit_power {
                results.extend(self.wake_input(at_ms, WakeInput::PowerExit, tracker));
            }
            let paused = tracker.pairing_operations().0
                || setup.as_deref().is_some_and(SetupSender::blocks_rewake);
            results.extend(self.wake_input(at_ms, WakeInput::RewakePaused(paused), tracker));
            let current = tracker.current();
            // Slot commands precede this input's new-host tracker commands.
            for index in 0..openut_runtime::Slot::COUNT {
                if current.departing[index]
                    && (!self.wake_observed.departing[index]
                        || current.connections[index] != self.wake_observed.connections[index])
                    && let Some(conn) = current.connections[index]
                    && let Some(slot) = openut_runtime::Slot::new(index as u8)
                {
                    results.extend(self.wake_input(
                        at_ms,
                        WakeInput::Departing { slot, conn },
                        tracker,
                    ));
                }
            }
        }
        results.extend(self.enqueue_outputs(at_ms, outputs, &mut display));
        #[cfg(feature = "unverified-commands")]
        {
            let current = tracker.current();
            for index in 0..openut_runtime::Slot::COUNT {
                if self.wake_observed.connections[index].is_some()
                    && current.connections[index].is_none()
                    && let Some(slot) = openut_runtime::Slot::new(index as u8)
                {
                    results.extend(self.wake_input(at_ms, WakeInput::Disconnected(slot), tracker));
                }
            }
            self.wake_observed = current;
            results.extend(self.wake_input(
                at_ms,
                WakeInput::PairingRefresh(tracker.pairing_refresh_context()),
                tracker,
            ));
            if let Some(status) = tracker.take_rf_status() {
                results.extend(self.wake_input(at_ms, WakeInput::Statuses(status), tracker));
            }
            let tick = self
                .wake_capture_us
                .take()
                .map_or(WakeInput::Tick, WakeInput::CapturedThrough);
            results.extend(self.wake_input(at_ms, tick, tracker));
        }
        results.extend(self.enqueue_setup(at_ms, &mut setup));
        results.extend(self.enqueue_power(at_ms, &mut power));
        self.apply_results(
            at_ms,
            tracker,
            results,
            &mut display,
            &mut setup,
            &mut power,
        );
        if was_active && self.queue.is_stopped() {
            self.stop_inner(at_ms, tracker, &mut setup, &mut power);
        }

        match self.worker.as_mut().map(SendWorker::try_result) {
            Some(Ok(Some(result))) if self.in_flight == Some(result.seq) => {
                self.in_flight = None;
                #[cfg(feature = "unverified-commands")]
                if let Some(reply) = result.pairing_slots {
                    tracker.observe_received_slots(reply);
                }
                #[cfg(feature = "unverified-commands")]
                if self.setup_in_flight.take().is_some() {
                    let _ = self.gate.set_setup_permit(None);
                }
                let done = self.queue.finish(result.seq, result.outcome, at_ms);
                #[cfg(feature = "unverified-commands")]
                if let (SendKind::Wake(query), Some(sent_at_us)) =
                    (result.send.kind, result.wake_sent_at_us)
                    && done
                        .as_ref()
                        .is_some_and(|done| done.outcome == SendOutcome::Sent)
                {
                    if let Some(reply) = result.pairing_slots.filter(|_| query.is_refresh()) {
                        let outputs = tracker.pairing_input(
                            reply.received_at_us / 1_000,
                            PairingInput::Slots(reply.slots),
                        );
                        let mut results =
                            self.queue
                                .publish(&self.gate, tracker.current(), false, at_ms);
                        results.extend(self.enqueue_outputs(at_ms, outputs, &mut display));
                        self.apply_results(
                            at_ms,
                            tracker,
                            results,
                            &mut display,
                            &mut setup,
                            &mut power,
                        );
                    }
                    let results = self.wake_input(
                        at_ms,
                        WakeInput::QuerySent {
                            seq: query.seq(),
                            sent_at_us,
                            reply: result.pairing_slots,
                        },
                        tracker,
                    );
                    self.apply_results(
                        at_ms,
                        tracker,
                        results,
                        &mut display,
                        &mut setup,
                        &mut power,
                    );
                }
                self.apply_results(at_ms, tracker, done, &mut display, &mut setup, &mut power);
                #[cfg(feature = "unverified-commands")]
                if let (SendKind::Pairing(query), Some(reply)) =
                    (result.send.kind, result.pairing_slots)
                {
                    let outputs = tracker.pairing_input(
                        at_ms,
                        PairingInput::QueryReply {
                            seq: query.seq,
                            slots: reply.slots,
                        },
                    );
                    let mut results =
                        self.queue
                            .publish(&self.gate, tracker.current(), false, at_ms);
                    results.extend(self.enqueue_outputs(at_ms, outputs, &mut display));
                    self.apply_results(
                        at_ms,
                        tracker,
                        results,
                        &mut display,
                        &mut setup,
                        &mut power,
                    );
                }
            }
            Some(Ok(Some(_)) | Err(_)) => {
                self.worker_failed(
                    at_ms,
                    tracker,
                    &mut display,
                    &mut setup,
                    &mut power,
                    SendOutcome::Failed,
                );
                return display;
            }
            Some(Ok(None)) | None => {}
        }

        #[cfg(feature = "unverified-commands")]
        {
            // A close/setup receipt can release the operation in this same step.
            // Start the reconnect delay at that release, not at the next input.
            let paused = tracker.pairing_operations().0
                || setup.as_deref().is_some_and(SetupSender::blocks_rewake);
            let mut results = self.wake_input(at_ms, WakeInput::RewakePaused(paused), tracker);
            results.extend(self.wake_input(
                at_ms,
                WakeInput::PairingRefresh(tracker.pairing_refresh_context()),
                tracker,
            ));
            self.apply_results(
                at_ms,
                tracker,
                results,
                &mut display,
                &mut setup,
                &mut power,
            );
        }

        if self.queue.is_stopped() {
            if self.in_flight.is_none() {
                drop(self.worker.take());
            }
            return display;
        }

        #[cfg(feature = "unverified-commands")]
        let wake_facts = self.wake_facts(tracker);
        #[cfg(feature = "unverified-commands")]
        let wake = &mut self.wake;
        #[cfg(feature = "unverified-commands")]
        let wake_unpairs = self.wake_unpairs;
        #[cfg(feature = "unverified-commands")]
        let wake_logs = &mut self.wake_logs;
        #[cfg(feature = "unverified-commands")]
        let preparing_power_exit = self.preparing_power_exit;
        #[cfg(not(feature = "unverified-commands"))]
        let preparing_power_exit = false;
        let next = self.queue.poll_rechecked_selecting(&self.gate, tracker.current(), at_ms,
            |send| !preparing_power_exit || !matches!(send.kind, SendKind::Power(_)),
            |send| {
            #[cfg(feature = "unverified-commands")]
            if let SendKind::Wake(intent) = send.kind {
                let mut facts = wake_facts;
                if !facts.permitted {
                    return Err(DropReason::Stopped);
                }
                if intent.id() == openut_command::CommandId::Dc03w {
                    for (index, latest) in wake_unpairs.iter().enumerate() {
                        facts.unpairing[index] |= latest.is_some_and(|pressed| pressed >= intent.at_ms());
                    }
                }
                let narrowed = wake.as_mut().and_then(|wake| wake.recheck(intent, facts));
                let selected = narrowed.map(|send| send.selected()).unwrap_or([false; openut_runtime::Slot::COUNT]);
                let removed: [bool; openut_runtime::Slot::COUNT] = std::array::from_fn(|index| intent.selected()[index] && !selected[index]);
                let connected = std::array::from_fn(|index| removed[index] && facts.current.connections[index].is_some());
                let unpaired = std::array::from_fn(|index| removed[index] && facts.unpairing[index]);
                if connected.contains(&true) { wake_logs.push(WakeLog::Changed(connected)); }
                if unpaired.contains(&true) { wake_logs.push(WakeLog::UnpairChanged(unpaired)); }
                let Some(intent) = narrowed else { return Err(DropReason::SlotChanged); };
                let mut send = send;
                send.kind = SendKind::Wake(intent);
                send.valid = if let Some((_, conn)) = intent.departure() { Validity::DepartureSlot { conn } }
                    else if intent.id() == openut_command::CommandId::Dc04w { Validity::Dongle }
                    else { Validity::VacantSlots(intent.selected()) };
                return Ok(send);
            }
            Ok(send)
        }, |send| {
                #[cfg(feature = "unverified-commands")]
                if self.exiting
                    && !(self.allow_exit_power && matches!(send.kind, SendKind::Power(_)))
                    && !matches!(send.kind, SendKind::Pairing(intent)
                        if matches!(intent.id, openut_command::CommandId::Dc04 | openut_command::CommandId::Dc03c))
                {
                    return Err(DropReason::Stopped.into());
                }
                #[cfg(feature = "unverified-commands")]
                if self.worker.is_some() {
                    if let SendKind::Wake(intent) = send.kind {
                        return intent.build().map(|report| vec![report]).ok_or(DropReason::Stopped.into());
                    }
                    if let Some(intent) = setup_intent(send) {
                        let context = setup.as_deref().ok_or(DropReason::Stopped)?;
                        let reports = context.assemble(intent, tracker, self.wifi_country)?;
                        if reports.len() != 1 {
                            return Err(DropReason::Stopped.into());
                        }
                        return Ok(reports);
                    }
                    if let SendKind::Power(intent) = send.kind {
                        let context = power.as_deref().ok_or(DropReason::Stopped)?;
                        if !context.is_current(intent) {
                            return Err(DropReason::Stopped.into());
                        }
                        let reports = context.assemble(intent, tracker)?;
                        if reports.len() != 1 {
                            return Err(DropReason::Stopped.into());
                        }
                        return Ok(reports);
                    }
                    let camera_rate = self
                        .camera_rates
                        .get(&send.seq.0)
                        .copied()
                        .map(command_camera_rate)
                        .unwrap_or(self.camera_rate);
                    return tracker
                        .assemble(send, unix_s, camera_rate, self.wifi_country)
                        .map_err(PrepareError::from);
                }
                let _ = (send, unix_s);
                Err(PrepareError::Assembly(
                    openut_command::AssemblyError::Unavailable,
                ))
            });
        match next {
            QueuePoll::Waiting => {}
            QueuePoll::Finished(results) => self.apply_results(
                at_ms,
                tracker,
                results,
                &mut display,
                &mut setup,
                &mut power,
            ),
            QueuePoll::Handoff(handed) => {
                #[cfg(feature = "unverified-commands")]
                if let Some(intent) = setup_intent(handed.send) {
                    match self.gate.set_setup_permit(Some(handed.seq)) {
                        Ok(applied) if !applied.was_stopped => {}
                        _ => {
                            let done = self.queue.finish(
                                handed.seq,
                                SendOutcome::Dropped(DropReason::Stopped),
                                at_ms,
                            );
                            self.apply_results(
                                at_ms,
                                tracker,
                                done,
                                &mut display,
                                &mut setup,
                                &mut power,
                            );
                            self.stop_inner(at_ms, tracker, &mut setup, &mut power);
                            return display;
                        }
                    }
                    self.setup_in_flight = Some(intent);
                }
                let rejection =
                    if matches!(handed.send.kind, SendKind::Setup(_) | SendKind::Power(_)) {
                        SendOutcome::Dropped(DropReason::Stopped)
                    } else {
                        SendOutcome::Failed
                    };
                self.in_flight = Some(handed.seq);
                if !self
                    .worker
                    .as_mut()
                    .is_some_and(|worker| worker.try_submit(*handed).is_ok())
                {
                    self.worker_failed(
                        at_ms,
                        tracker,
                        &mut display,
                        &mut setup,
                        &mut power,
                        rejection,
                    );
                }
            }
        }
        if self.queue.is_stopped() && self.worker.is_some() {
            self.stop_inner(at_ms, tracker, &mut setup, &mut power);
        }
        display
    }

    /// Establish the stopped gate and downgrade immediately. Keep an outstanding receipt
    /// available for later nonblocking `step` calls. Dropping the transport never waits.
    #[cfg(any(test, not(feature = "unverified-commands")))]
    pub(super) fn stop(&mut self, at_ms: u64, tracker: &mut TrackerEvents) {
        self.stop_inner(at_ms, tracker, &mut None, &mut None);
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn stop_with_setup(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        setup: &mut impl SetupSender,
    ) {
        self.stop_inner(at_ms, tracker, &mut Some(setup), &mut None);
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn stop_with_power(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        power: &mut impl PowerSender,
    ) {
        self.stop_inner(at_ms, tracker, &mut None, &mut Some(power));
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn stop_with_operations(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        mut setup: Option<&mut dyn SetupSender>,
        mut power: Option<&mut dyn PowerSender>,
    ) {
        self.stop_inner(at_ms, tracker, &mut setup, &mut power);
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn stop_after_notice_with_operations(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        notice: StopNotice,
        setup: Option<&mut dyn SetupSender>,
        power: Option<&mut dyn PowerSender>,
    ) {
        self.record_stop_notice(notice);
        self.stop_with_operations(at_ms, tracker, setup, power);
    }

    fn stop_inner(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        setup: &mut Option<&mut dyn SetupSender>,
        power: &mut Option<&mut dyn PowerSender>,
    ) {
        let mut results = self
            .queue
            .publish(&self.gate, tracker.current(), true, at_ms);
        #[cfg(feature = "unverified-commands")]
        results.extend(self.wake_input(at_ms, WakeInput::Stop, tracker));
        results.extend(self.enqueue_setup(at_ms, setup));
        results.extend(self.enqueue_power(at_ms, power));
        #[cfg(feature = "unverified-commands")]
        if self.worker.is_some() {
            tracker.downgrade();
        }
        if self.in_flight.is_none() {
            drop(self.worker.take());
        }
        self.apply_results(at_ms, tracker, results, &mut Vec::new(), setup, power);
    }

    /// Keep the original boundary observation when the safety thread stopped the gate first.
    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn stop_after_notice(
        &mut self,
        now_ms: u64,
        tracker: &mut TrackerEvents,
        notice: StopNotice,
    ) {
        self.record_stop_notice(notice);
        self.stop(now_ms, tracker);
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn stop_after_notice_with_setup(
        &mut self,
        now_ms: u64,
        tracker: &mut TrackerEvents,
        notice: StopNotice,
        setup: &mut impl SetupSender,
    ) {
        self.record_stop_notice(notice);
        self.stop_with_setup(now_ms, tracker, setup);
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(super) fn stop_after_notice_with_power(
        &mut self,
        now_ms: u64,
        tracker: &mut TrackerEvents,
        notice: StopNotice,
        power: &mut impl PowerSender,
    ) {
        self.record_stop_notice(notice);
        self.stop_with_power(now_ms, tracker, power);
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn record_stop_notice(&mut self, notice: StopNotice) {
        if let Some(started) = notice.started {
            self.queue
                .record_started_before_change(started, DropReason::Stopped, notice.at_ms);
        }
    }

    pub(super) fn take_logs(&mut self) -> Vec<SendLog> {
        self.queue.take_logs()
    }

    fn worker_failed(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        display: &mut Vec<Output>,
        setup: &mut Option<&mut dyn SetupSender>,
        power: &mut Option<&mut dyn PowerSender>,
        outcome: SendOutcome,
    ) {
        let seq = self.in_flight;
        self.stop_inner(at_ms, tracker, setup, power);
        drop(self.worker.take());
        self.in_flight = None;
        #[cfg(feature = "unverified-commands")]
        {
            self.setup_in_flight = None;
        }
        if let Some(seq) = seq {
            let done = self.queue.finish(seq, outcome, at_ms);
            self.apply_results(at_ms, tracker, done, display, setup, power);
        }
    }

    fn enqueue_outputs(
        &mut self,
        at_ms: u64,
        outputs: Vec<Output>,
        display: &mut Vec<Output>,
    ) -> Vec<SendResult> {
        let mut results = Vec::new();
        for output in outputs {
            match output {
                Output::Send(send) => {
                    if send.kind == SendKind::CameraRate {
                        let selected = self.frequency.as_ref().map_or_else(
                            || self.fallback_camera_rate(),
                            |frequency| frequency.snapshot().rate,
                        );
                        self.camera_rates.entry(send.seq.0).or_insert(selected);
                    }
                    results.extend(self.queue.enqueue(send, at_ms));
                }
                #[cfg(feature = "unverified-commands")]
                Output::Log(mut log) if log.kind == openut_runtime::LogKind::DepartureTimedOut => {
                    let outcome = log.target.and_then(|target| {
                        let conn = self.wake_observed.connections[target.slot.index()]?;
                        self.wake.as_ref()?.departure_outcome(target.slot, conn)
                    });
                    log.kind = openut_runtime::LogKind::DepartureTimedOutWake { outcome };
                    display.push(Output::Log(log));
                }
                _ => display.push(output),
            }
        }
        results
    }

    fn fallback_camera_rate(&self) -> SelectedCameraRate {
        #[cfg(feature = "unverified-commands")]
        {
            match self.camera_rate {
                CameraRate::Hz50 => SelectedCameraRate::Hz50,
                CameraRate::Hz60 => SelectedCameraRate::Hz60,
            }
        }
        #[cfg(not(feature = "unverified-commands"))]
        SelectedCameraRate::Hz60
    }

    fn enqueue_setup(
        &mut self,
        at_ms: u64,
        setup: &mut Option<&mut dyn SetupSender>,
    ) -> Vec<SendResult> {
        let Some(setup) = setup else {
            return Vec::new();
        };
        setup
            .take_sends()
            .into_iter()
            .filter_map(|intent| {
                let send = setup_send(intent);
                if self.mode == Mode::Device {
                    self.queue.enqueue(send, at_ms)
                } else {
                    Some(SendResult {
                        send,
                        outcome: SendOutcome::Dropped(DropReason::Stopped),
                    })
                }
            })
            .collect()
    }

    fn enqueue_power(
        &mut self,
        at_ms: u64,
        power: &mut Option<&mut dyn PowerSender>,
    ) -> Vec<SendResult> {
        let Some(power) = power else {
            return Vec::new();
        };
        power
            .take_sends()
            .into_iter()
            .filter_map(|intent| {
                let send = Send {
                    seq: intent.seq,
                    kind: SendKind::Power(intent),
                    reason: SendReason::UserPower,
                    target: intent.target,
                    valid: intent.validity(),
                    at_ms: intent.at_ms,
                };
                if self.mode == Mode::Device {
                    self.queue.enqueue(send, at_ms)
                } else {
                    Some(SendResult {
                        send,
                        outcome: SendOutcome::Dropped(DropReason::Stopped),
                    })
                }
            })
            .collect()
    }

    fn apply_results(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        results: impl IntoIterator<Item = SendResult>,
        display: &mut Vec<Output>,
        setup: &mut Option<&mut dyn SetupSender>,
        power: &mut Option<&mut dyn PowerSender>,
    ) {
        let mut pending: VecDeque<_> = results.into_iter().collect();
        while let Some(result) = pending.pop_front() {
            #[cfg(feature = "unverified-commands")]
            if let SendKind::Wake(intent) = result.send.kind {
                let results = self.wake_input(
                    at_ms,
                    WakeInput::Outcome {
                        send: intent,
                        outcome: result.outcome,
                    },
                    tracker,
                );
                pending.extend(results);
                continue;
            }
            if let SendKind::Power(intent) = result.send.kind {
                if let Some(power) = power {
                    let outcome =
                        if self.mode == Mode::Shadow && result.outcome == SendOutcome::Sent {
                            SendOutcome::Dropped(DropReason::Stopped)
                        } else {
                            result.outcome
                        };
                    power.outcome(at_ms, intent, outcome);
                }
                continue;
            }
            if result.send.kind == SendKind::CameraRate
                && let Some(rate) = self.camera_rates.remove(&result.send.seq.0)
                && self.mode == Mode::Device
                && let Some(frequency) = &self.frequency
            {
                frequency.sent(result.send, rate, result.outcome);
            }
            if matches!(result.send.kind, SendKind::Setup(_)) {
                if let Some(setup) = setup {
                    setup.outcome(at_ms, result.send.seq, result.outcome);
                }
                continue;
            }
            // Shadow completion paces reports and unlocks the simulated FW1. It cannot report
            // a physical Wi-Fi assignment. Other outcomes use the same revalidation rules.
            if self.mode == Mode::Shadow && result.outcome == SendOutcome::Sent {
                continue;
            }
            let outputs = tracker.outcome(at_ms, &result.send, result.outcome);
            pending.extend(
                self.queue
                    .publish(&self.gate, tracker.current(), false, at_ms),
            );
            pending.extend(self.enqueue_outputs(at_ms, outputs, display));
        }
    }
}

#[cfg(feature = "unverified-commands")]
fn command_camera_rate(rate: SelectedCameraRate) -> CameraRate {
    match rate {
        SelectedCameraRate::Hz50 => CameraRate::Hz50,
        SelectedCameraRate::Hz60 => CameraRate::Hz60,
    }
}

fn setup_send(intent: SetupSend) -> Send {
    Send {
        seq: intent.seq,
        kind: SendKind::Setup(intent.kind),
        reason: SendReason::Setup,
        target: intent.connection.target,
        valid: Validity::Connection {
            conn: intent.connection.conn,
            host: None,
            wifi: None,
        },
        at_ms: intent.at_ms,
    }
}

#[cfg(feature = "unverified-commands")]
fn setup_intent(send: Send) -> Option<SetupSend> {
    let SendKind::Setup(kind) = send.kind else {
        return None;
    };
    let Validity::Connection { conn, .. } = send.valid else {
        return None;
    };
    Some(SetupSend {
        seq: send.seq,
        connection: SetupConnection {
            target: send.target,
            conn,
        },
        kind,
        at_ms: send.at_ms,
    })
}

impl Drop for K4Transport {
    fn drop(&mut self) {
        if self.worker.is_some() {
            // A caller exiting early must also stop any outstanding buffered handoff.
            let _ = self.gate.publish(Current::default(), true);
        }
    }
}

#[cfg(test)]
mod tests;
