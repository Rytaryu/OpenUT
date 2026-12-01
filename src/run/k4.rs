//! Connect the tracker runtime to its shadow or physical send queue on the main thread.

use std::collections::VecDeque;
use std::sync::Arc;

#[cfg(feature = "unverified-commands")]
use openut_command::CameraRate;
#[cfg(feature = "unverified-commands")]
use openut_runtime::DropReason;
#[cfg(feature = "unverified-commands")]
use openut_runtime::SendKind;
#[cfg(feature = "unverified-commands")]
use openut_runtime::pairing::PairingInput;
use openut_runtime::{Current, Output, SendOutcome};

use crate::dongle_send::queue::{Mode, QueuePoll, SendLog, SendResult};
use crate::dongle_send::{SendGate, SendQueue, SendSeq, SendWorker};

use super::display::input::TrackerEvents;
#[cfg(feature = "unverified-commands")]
use super::send_safety::StopNotice;

pub(super) struct K4Transport {
    gate: Arc<SendGate>,
    queue: SendQueue,
    worker: Option<SendWorker>,
    in_flight: Option<SendSeq>,
    mode: Mode,
    #[cfg(feature = "unverified-commands")]
    camera_rate: CameraRate,
    #[cfg(feature = "unverified-commands")]
    wifi_country: [u8; 2],
}

impl K4Transport {
    pub(super) fn shadow(gap_ms: u64, current: Current) -> Self {
        Self {
            gate: Arc::new(SendGate::new(current)),
            queue: SendQueue::new(gap_ms, Mode::Shadow),
            worker: None,
            in_flight: None,
            mode: Mode::Shadow,
            #[cfg(feature = "unverified-commands")]
            camera_rate: CameraRate::Hz50,
            #[cfg(feature = "unverified-commands")]
            wifi_country: *b"FR",
        }
    }

    #[cfg(feature = "unverified-commands")]
    pub(super) fn with_worker(
        gap_ms: u64,
        gate: Arc<SendGate>,
        worker: SendWorker,
        camera_rate: CameraRate,
        wifi_country: [u8; 2],
    ) -> Self {
        Self {
            gate,
            queue: SendQueue::new(gap_ms, Mode::Device),
            worker: Some(worker),
            in_flight: None,
            mode: Mode::Device,
            camera_rate,
            wifi_country,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.worker.is_some() && !self.queue.is_stopped()
    }

    pub(super) fn needs_tick(&self) -> bool {
        self.in_flight.is_some() || self.queue.has_work()
    }

    #[cfg(all(windows, feature = "unverified-commands"))]
    pub(super) fn safety_gate(&self) -> Arc<SendGate> {
        Arc::clone(&self.gate)
    }

    /// Publish facts from the current input before consuming a receipt or attempting a handoff.
    pub(super) fn step(
        &mut self,
        at_ms: u64,
        unix_s: u64,
        tracker: &mut TrackerEvents,
        outputs: Vec<Output>,
    ) -> Vec<Output> {
        let was_active = self.active();
        let mut display = Vec::new();
        let mut results = self
            .queue
            .publish(&self.gate, tracker.current(), false, at_ms);
        results.extend(self.enqueue_outputs(at_ms, outputs, &mut display));
        self.apply_results(at_ms, tracker, results, &mut display);
        if was_active && self.queue.is_stopped() {
            self.stop(at_ms, tracker);
        }

        match self.worker.as_mut().map(SendWorker::try_result) {
            Some(Ok(Some(result))) if self.in_flight == Some(result.seq) => {
                self.in_flight = None;
                let done = self.queue.finish(result.seq, result.outcome, at_ms);
                self.apply_results(at_ms, tracker, done, &mut display);
                #[cfg(feature = "unverified-commands")]
                if let (SendKind::Pairing(query), Some(slots)) =
                    (result.send.kind, result.pairing_slots)
                {
                    let outputs = tracker.pairing_input(
                        at_ms,
                        PairingInput::QueryReply {
                            seq: query.seq,
                            slots,
                        },
                    );
                    let mut results =
                        self.queue
                            .publish(&self.gate, tracker.current(), false, at_ms);
                    results.extend(self.enqueue_outputs(at_ms, outputs, &mut display));
                    self.apply_results(at_ms, tracker, results, &mut display);
                }
            }
            Some(Ok(Some(_)) | Err(_)) => {
                self.worker_failed(at_ms, tracker, &mut display);
                return display;
            }
            Some(Ok(None)) | None => {}
        }

        if self.queue.is_stopped() {
            if self.in_flight.is_none() {
                drop(self.worker.take());
            }
            return display;
        }

        let next = self
            .queue
            .poll(&self.gate, tracker.current(), at_ms, |send| {
                #[cfg(feature = "unverified-commands")]
                if self.worker.is_some() {
                    return tracker.assemble(send, unix_s, self.camera_rate, self.wifi_country);
                }
                let _ = (send, unix_s);
                None
            });
        match next {
            QueuePoll::Waiting => {}
            QueuePoll::Finished(results) => {
                self.apply_results(at_ms, tracker, results, &mut display)
            }
            QueuePoll::Handoff(handed) => {
                self.in_flight = Some(handed.seq);
                if !self
                    .worker
                    .as_mut()
                    .is_some_and(|worker| worker.try_submit(*handed).is_ok())
                {
                    self.worker_failed(at_ms, tracker, &mut display);
                }
            }
        }
        if self.queue.is_stopped() && self.worker.is_some() {
            self.stop(at_ms, tracker);
        }
        display
    }

    /// Establish the stopped gate and downgrade immediately. Keep an outstanding receipt
    /// available for later nonblocking `step` calls. Dropping the transport never waits.
    pub(super) fn stop(&mut self, at_ms: u64, tracker: &mut TrackerEvents) {
        let results = self
            .queue
            .publish(&self.gate, tracker.current(), true, at_ms);
        #[cfg(feature = "unverified-commands")]
        if self.worker.is_some() {
            tracker.downgrade();
        }
        if self.in_flight.is_none() {
            drop(self.worker.take());
        }
        self.apply_results(at_ms, tracker, results, &mut Vec::new());
    }

    /// Keep the original boundary observation when the safety thread stopped the gate first.
    #[cfg(feature = "unverified-commands")]
    pub(super) fn stop_after_notice(
        &mut self,
        now_ms: u64,
        tracker: &mut TrackerEvents,
        notice: StopNotice,
    ) {
        self.record_stop_notice(notice);
        self.stop(now_ms, tracker);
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
    ) {
        let seq = self.in_flight;
        self.stop(at_ms, tracker);
        drop(self.worker.take());
        self.in_flight = None;
        if let Some(seq) = seq {
            let done = self.queue.finish(seq, SendOutcome::Failed, at_ms);
            self.apply_results(at_ms, tracker, done, display);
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
                Output::Send(send) => results.extend(self.queue.enqueue(send, at_ms)),
                _ => display.push(output),
            }
        }
        results
    }

    fn apply_results(
        &mut self,
        at_ms: u64,
        tracker: &mut TrackerEvents,
        results: impl IntoIterator<Item = SendResult>,
        display: &mut Vec<Output>,
    ) {
        let mut pending: VecDeque<_> = results.into_iter().collect();
        while let Some(result) = pending.pop_front() {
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
