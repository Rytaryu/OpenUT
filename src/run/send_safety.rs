//! Closes the send gate without depending on the main thread's output progress.

use std::sync::{Arc, Mutex, PoisonError};
#[cfg(any(feature = "unverified-commands", test))]
use std::time::Duration;

use crate::dongle_send::{SendGate, Started};

pub(super) use openut_runtime::operations::StopReason as SafetyReason;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StopNotice {
    pub at_ms: u64,
    pub reason: SafetyReason,
    pub started: Option<Started>,
}

pub(super) struct SendSafety {
    gate: Arc<SendGate>,
    notice: Mutex<Option<StopNotice>>,
}

impl SendSafety {
    pub(super) fn new(gate: Arc<SendGate>) -> Self {
        Self {
            gate,
            notice: Mutex::new(None),
        }
    }

    pub(super) fn trip(&self, at_ms: u64, reason: SafetyReason) {
        let mut notice = self.notice.lock().unwrap_or_else(PoisonError::into_inner);
        if notice.is_none() {
            let started = self
                .gate
                .latch_stop()
                .ok()
                .filter(|applied| !applied.was_stopped)
                .and_then(|applied| applied.started);
            *notice = Some(StopNotice {
                at_ms,
                reason,
                started,
            });
        }
    }

    pub(super) fn notice(&self) -> Option<StopNotice> {
        *self.notice.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(feature = "unverified-commands")]
pub(super) fn operation_gate(
    scope: openut_runtime::operations::Scope,
    notice: Option<StopNotice>,
    hub_running: bool,
    dongle_present: bool,
    has_trackers: bool,
    has_attached: bool,
) -> openut_runtime::operations::Gate {
    openut_runtime::operations::Gate {
        scope,
        hub_running,
        stopped: notice.map(|notice| notice.reason),
        dongle_present,
        has_trackers,
        has_attached,
    }
}

/// A missing source cannot recover in these exit waits; only the displayed reason changes.
#[cfg(feature = "unverified-commands")]
pub(super) fn missing_dongle_reason(
    notice: Option<StopNotice>,
    hub_running: bool,
) -> openut_runtime::operations::BlockReason {
    use openut_runtime::operations::{BlockReason, Decision, Operation, Operations, Scope};
    let gate = operation_gate(Scope::default(), notice, hub_running, false, false, false);
    match Operations::default().decide(Operation::Pair, gate) {
        Decision::Block(reason) => reason,
        // The missing source always blocks, even if admission rules are extended later.
        Decision::Allow | Decision::Ignore => BlockReason::DongleMissing,
    }
}

#[cfg(feature = "unverified-commands")]
pub(super) fn operation_state(
    tracking: &super::display::input::TrackerEvents,
    setup: Option<&super::setup_io::SetupRuntime>,
    power: Option<&super::power_io::PowerRuntime>,
) -> openut_runtime::operations::Operations {
    let (pairing, unpair) = tracking.pairing_operations();
    openut_runtime::operations::Operations {
        pairing,
        unpair,
        setup: setup.is_some_and(|setup| setup.flow().operation_active()),
        power: power.map_or([false; openut_runtime::Slot::COUNT], |power| {
            power.busy_slots()
        }),
    }
}

#[cfg(feature = "unverified-commands")]
pub(super) fn pairing_block(
    reason: openut_runtime::operations::BlockReason,
) -> openut_runtime::pairing::PairingBlock {
    use openut_runtime::operations::{BlockReason, Conflict, StopReason};
    use openut_runtime::pairing::PairingBlock;
    match reason {
        BlockReason::HubRunning => PairingBlock::HubRunning,
        BlockReason::Stopped(StopReason::HubAppeared) => PairingBlock::HubAppeared,
        BlockReason::Stopped(StopReason::CaptureOverflow) => PairingBlock::CaptureOverflow,
        BlockReason::Stopped(StopReason::DongleRemoved) => PairingBlock::DongleStopped,
        BlockReason::DongleMissing => PairingBlock::DongleMissing,
        BlockReason::OutsideScope => PairingBlock::TrialDisabled,
        BlockReason::Conflict(reason) => PairingBlock::Conflict(reason),
        // The core never produces setup-only conditions for a pairing action.
        BlockReason::NoTrackers | BlockReason::AttachedTrackers => {
            PairingBlock::Conflict(Conflict::Setup)
        }
    }
}

#[cfg(feature = "unverified-commands")]
pub(super) fn power_block(
    reason: openut_runtime::operations::BlockReason,
) -> openut_runtime::power::PowerBlock {
    use openut_runtime::operations::{BlockReason, Conflict, StopReason};
    use openut_runtime::power::PowerBlock;
    match reason {
        BlockReason::HubRunning => PowerBlock::HubRunning,
        BlockReason::Stopped(StopReason::HubAppeared) => PowerBlock::HubAppeared,
        BlockReason::Stopped(StopReason::CaptureOverflow) => PowerBlock::CaptureOverflow,
        BlockReason::Stopped(StopReason::DongleRemoved) => PowerBlock::DongleStopped,
        BlockReason::DongleMissing => PowerBlock::DongleMissing,
        BlockReason::OutsideScope => PowerBlock::TrialDisabled,
        BlockReason::Conflict(reason) => PowerBlock::Conflict(reason),
        BlockReason::NoTrackers | BlockReason::AttachedTrackers => {
            PowerBlock::Conflict(Conflict::Setup)
        }
    }
}

#[cfg(feature = "unverified-commands")]
pub(super) fn setup_block(
    reason: openut_runtime::operations::BlockReason,
) -> openut_runtime::setup::Failure {
    use openut_runtime::operations::{BlockReason, StopReason};
    use openut_runtime::setup::Failure;
    match reason {
        BlockReason::HubRunning => Failure::HubRunning,
        BlockReason::Stopped(StopReason::HubAppeared) => Failure::HubAppeared,
        BlockReason::Stopped(StopReason::CaptureOverflow) => Failure::CaptureOverflow,
        BlockReason::Stopped(StopReason::DongleRemoved) => Failure::DongleStopped,
        BlockReason::DongleMissing => Failure::DongleRemoved,
        BlockReason::OutsideScope => Failure::SendingDisabled,
        BlockReason::NoTrackers => Failure::NoTrackers,
        BlockReason::AttachedTrackers => Failure::AttachedTrackers,
        BlockReason::Conflict(reason) => Failure::Conflict(reason),
    }
}

#[cfg(feature = "unverified-commands")]
fn continuation_gate(
    notice: Option<StopNotice>,
    hub_running: bool,
    active: bool,
) -> openut_runtime::operations::Gate {
    operation_gate(
        openut_runtime::operations::Scope {
            pairing: active,
            setup: active,
            power: active,
        },
        notice,
        hub_running,
        true,
        true,
        false,
    )
}

#[cfg(feature = "unverified-commands")]
pub(super) fn pairing_allowed(
    notice: Option<StopNotice>,
    hub_running: bool,
    active: bool,
) -> Result<(), openut_runtime::pairing::PairingBlock> {
    use openut_runtime::operations::{Decision, Operation, Operations};
    match Operations::default().decide(
        Operation::Pair,
        continuation_gate(notice, hub_running, active),
    ) {
        Decision::Allow | Decision::Ignore => Ok(()),
        Decision::Block(reason) => Err(pairing_block(reason)),
    }
}

#[cfg(feature = "unverified-commands")]
pub(super) fn power_allowed(
    notice: Option<StopNotice>,
    hub_running: bool,
    active: bool,
) -> Result<(), openut_runtime::power::PowerBlock> {
    openut_runtime::operations::Operations::default()
        .power_targets(continuation_gate(notice, hub_running, active))
        .map(|_| ())
        .map_err(power_block)
}

#[cfg(feature = "unverified-commands")]
pub(super) fn setup_restart_required(
    notice: Option<StopNotice>,
    hub_running: bool,
    active: bool,
) -> Option<openut_runtime::setup::Failure> {
    use openut_runtime::operations::{Decision, Operation, Operations};
    match Operations::default().decide(
        Operation::Setup,
        continuation_gate(notice, hub_running, active),
    ) {
        Decision::Allow | Decision::Ignore => None,
        Decision::Block(reason) => Some(setup_block(reason)),
    }
}

/// Probe immediately, then begin each subsequent probe one interval from the last.
/// `wait` returns false when the caller requests termination.
#[cfg(any(feature = "unverified-commands", test))]
pub(super) fn monitor(
    safety: &SendSafety,
    interval_ms: u64,
    mut now_ms: impl FnMut() -> u64,
    mut server_running: impl FnMut() -> bool,
    mut wait: impl FnMut(Duration) -> bool,
) {
    while safety.notice().is_none() {
        let started = now_ms();
        if server_running() {
            safety.trip(now_ms(), SafetyReason::HubAppeared);
            return;
        }
        let remaining = interval_ms.saturating_sub(now_ms().saturating_sub(started));
        if !wait(Duration::from_millis(remaining)) {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
