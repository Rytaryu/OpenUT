//! Bounded status refreshes after a wake or a pairing-dialog change.

use crate::Current;
use crate::pairing::PairingRefreshContext;

use super::ReceivedSlots;

pub const REWAKE_CHECK_MS: u64 = 1_000;
pub const PAIR_REFRESH_AFTER_MS: u64 = 1_000;
pub const PAIR_REFRESH_RETRY_MS: u64 = 3_000;
const MAX_DIALOG_QUERIES: u8 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RefreshRequest {
    after_wake: bool,
    dialog_generation: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
struct DialogBatch {
    generation: u64,
    due_ms: u64,
    queries: u8,
}

#[derive(Default)]
pub(super) struct RefreshState {
    pairing: PairingRefreshContext,
    last_change: Option<u64>,
    after_wake_ms: Option<u64>,
    dialog: Option<DialogBatch>,
}

impl RefreshState {
    pub(super) fn wake_sent(&mut self, at_ms: u64) {
        self.after_wake_ms = Some(at_ms.saturating_add(REWAKE_CHECK_MS));
    }

    pub(super) fn pairing(&mut self, context: PairingRefreshContext) {
        self.pairing = context;
        if !context.active {
            self.dialog = None;
            return;
        }
        if let Some(change) = context.change
            && self.last_change != Some(change.generation)
        {
            self.last_change = Some(change.generation);
            self.dialog = Some(DialogBatch {
                generation: change.generation,
                due_ms: change.at_ms.saturating_add(PAIR_REFRESH_AFTER_MS),
                queries: 0,
            });
        }
    }

    pub(super) fn due_ms(&self) -> Option<u64> {
        if self.pairing.busy {
            return None;
        }
        self.after_wake_ms
            .into_iter()
            .chain(self.dialog.map(|batch| batch.due_ms))
            .min()
    }

    pub(super) fn take_due(&mut self, at_ms: u64) -> Option<RefreshRequest> {
        if self.due_ms().is_none_or(|due| at_ms < due) {
            return None;
        }
        let after_wake = self.after_wake_ms.is_some_and(|due| due <= at_ms);
        if after_wake {
            self.after_wake_ms = None;
        }
        let dialog_generation = self.dialog.as_mut().and_then(|batch| {
            if batch.due_ms > at_ms {
                return None;
            }
            batch.queries += 1;
            Some(batch.generation)
        });
        Some(RefreshRequest {
            after_wake,
            dialog_generation,
        })
    }

    pub(super) fn allowed(&self, request: RefreshRequest) -> bool {
        !self.pairing.busy && (request.after_wake || self.pairing.active)
    }

    pub(super) fn finished(
        &mut self,
        request: RefreshRequest,
        reply: Option<ReceivedSlots>,
        current: Current,
    ) {
        let Some(batch) = self
            .dialog
            .as_mut()
            .filter(|batch| request.dialog_generation == Some(batch.generation))
        else {
            return;
        };
        let retry_at = reply.filter(|reply| {
            self.pairing.active && batch.queries < MAX_DIALOG_QUERIES && {
                reply
                    .slots
                    .into_iter()
                    .zip(current.connections)
                    .any(|(status, conn)| conn.is_none() && matches!(status.status, 6 | 8))
            }
        });
        if let Some(reply) = retry_at {
            let reply_ms = reply.received_at_us / 1_000;
            batch.due_ms = reply_ms.saturating_add(PAIR_REFRESH_RETRY_MS);
        } else {
            self.dialog = None;
        }
    }

    pub(super) fn cancel(&mut self) {
        self.after_wake_ms = None;
        self.dialog = None;
    }
}
