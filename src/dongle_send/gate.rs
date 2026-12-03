//! Serialize publication and acceptance without holding the lock during transport I/O.

use std::sync::{Mutex, PoisonError};

use openut_command::{CommandId, Report};
#[cfg(feature = "unverified-commands")]
use openut_runtime::SendKind;
use openut_runtime::{Current, DropReason, Send, SendOutcome, SendReason, Target, Validity};

use super::FeatureSink;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SendSeq(pub u64);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct GateVersion(pub u64);

/// An accepted send whose worker has yet to clear its marker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Started {
    pub seq: SendSeq,
    pub id: CommandId,
    pub target: Target,
    pub reason: SendReason,
    pub valid: Validity,
    pub version: GateVersion,
}

/// The version and accepted send at the instant the update took effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Applied {
    pub version: GateVersion,
    pub started: Option<Started>,
    /// The gate was already stopped when this update acquired the lock.
    pub was_stopped: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GateBroken;

pub struct Handed {
    pub seq: SendSeq,
    pub send: Send,
    pub report: Report,
}

struct GateState {
    current: Current,
    stopped: bool,
    version: GateVersion,
    started: Option<Started>,
    #[cfg(feature = "unverified-commands")]
    setup_permit: Option<SendSeq>,
}

impl GateState {
    fn advance_version(&mut self) -> Result<(), GateBroken> {
        let Some(next) = self.version.0.checked_add(1) else {
            self.stopped = true;
            return Err(GateBroken);
        };
        self.version = GateVersion(next);
        Ok(())
    }

    fn applied(&self, was_stopped: bool) -> Applied {
        Applied {
            version: self.version,
            started: self.started,
            was_stopped,
        }
    }
}

pub struct SendGate {
    state: Mutex<GateState>,
    #[cfg(test)]
    hook: Option<Box<dyn Fn(HookPoint) + std::marker::Send + Sync>>,
}

impl SendGate {
    pub fn new(current: Current) -> Self {
        Self {
            state: Mutex::new(GateState {
                current,
                stopped: false,
                version: GateVersion(0),
                started: None,
                #[cfg(feature = "unverified-commands")]
                setup_permit: None,
            }),
            #[cfg(test)]
            hook: None,
        }
    }

    #[cfg(all(test, feature = "unverified-commands"))]
    pub(crate) fn with_hook(
        current: Current,
        hook: impl Fn(HookPoint) + std::marker::Send + Sync + 'static,
    ) -> Self {
        Self {
            hook: Some(Box::new(hook)),
            ..Self::new(current)
        }
    }

    /// Publish updated validity facts and observe the send already accepted, if any.
    /// The stop flag remains set for the lifetime of this gate.
    pub fn publish(&self, current: Current, stopped: bool) -> Result<Applied, GateBroken> {
        #[cfg(test)]
        self.pause(HookPoint::BeforePublishLock);
        let mut state = self.state.lock().map_err(|_| GateBroken)?;
        let was_stopped = state.stopped;
        state.advance_version()?;
        state.current = current;
        state.stopped |= stopped;
        Ok(state.applied(was_stopped))
    }

    /// Stop independently of the main thread, preserving its current validity facts.
    pub fn latch_stop(&self) -> Result<Applied, GateBroken> {
        #[cfg(test)]
        self.pause(HookPoint::BeforePublishLock);
        let mut state = self.state.lock().map_err(|_| GateBroken)?;
        let was_stopped = state.stopped;
        state.stopped = true;
        state.advance_version()?;
        Ok(state.applied(was_stopped))
    }

    /// Only the current setup handoff may enter the worker. Revoke it when the
    /// setup state changes before the worker accepts that report.
    #[cfg(all(feature = "unverified-commands", any(windows, test)))]
    pub(crate) fn set_setup_permit(&self, seq: Option<SendSeq>) -> Result<Applied, GateBroken> {
        let mut state = self.state.lock().map_err(|_| GateBroken)?;
        let was_stopped = state.stopped;
        state.advance_version()?;
        state.setup_permit = if state.stopped { None } else { seq };
        Ok(state.applied(was_stopped))
    }

    /// Accept a single report, call the sink outside the lock, and clear the marker.
    pub fn send_checked<S: FeatureSink>(&self, sink: &mut S, handed: Handed) -> SendOutcome {
        self.send_checked_observing(sink, handed, || {})
    }

    pub(super) fn send_checked_observing<S: FeatureSink>(
        &self,
        sink: &mut S,
        handed: Handed,
        observe_sent: impl FnOnce(),
    ) -> SendOutcome {
        #[cfg(test)]
        self.pause(HookPoint::BeforeCheckLock);
        if let Err(reason) = self.accept(&handed) {
            return SendOutcome::Dropped(reason);
        }

        #[cfg(test)]
        self.pause(HookPoint::AfterAccept);
        let sent = sink.send(&handed.report);
        if sent {
            observe_sent();
        }
        #[cfg(test)]
        self.pause(HookPoint::AfterSink);
        // Preserve the physical result if another thread poisoned the gate during I/O.
        // Recovering this guard clears only the marker and leaves the gate poisoned.
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .started = None;
        #[cfg(test)]
        self.pause(HookPoint::AfterClear);

        if sent {
            SendOutcome::Sent
        } else {
            SendOutcome::Failed
        }
    }

    fn accept(&self, handed: &Handed) -> Result<(), DropReason> {
        let mut state = self.state.lock().map_err(|_| DropReason::Stopped)?;
        #[cfg(test)]
        self.pause(HookPoint::BeforeCheck);
        if state.stopped || state.started.is_some() {
            return Err(DropReason::Stopped);
        }
        #[cfg(feature = "unverified-commands")]
        if matches!(handed.send.kind, SendKind::Setup(_))
            && state.setup_permit.take() != Some(handed.seq)
        {
            return Err(DropReason::Stopped);
        }
        handed
            .send
            .valid
            .check(handed.send.target, &state.current)?;
        state.started = Some(Started {
            seq: handed.seq,
            id: handed.send.id(),
            target: handed.send.target,
            reason: handed.send.reason,
            valid: handed.send.valid,
            version: state.version,
        });
        Ok(())
    }

    #[cfg(test)]
    fn pause(&self, point: HookPoint) {
        if let Some(hook) = &self.hook {
            hook(point);
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HookPoint {
    BeforePublishLock,
    BeforeCheckLock,
    BeforeCheck,
    AfterAccept,
    AfterSink,
    AfterClear,
}

#[cfg(all(test, feature = "unverified-commands"))]
mod tests;
