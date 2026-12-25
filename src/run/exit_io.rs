//! In-memory shutdown requests and snapshots; the runtime keeps ownership of device I/O.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use openut_core::display::{DeviceRow, DisplayModel};
use openut_core::state::Connection;
use openut_runtime::exit::ExitResult;
use openut_runtime::power::PowerAction;

use super::ActionRejected;
use super::power_io::PowerSnapshot;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExitStage {
    #[default]
    Idle,
    Powering,
    Complete,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExitSnapshot {
    pub can_power_off: bool,
    pub stage: ExitStage,
    pub display: DisplayModel,
    /// Indices into `display`, in its original row order.
    pub failed_rows: Vec<usize>,
}

#[derive(Default)]
struct Published {
    latest: Option<ExitSnapshot>,
    /// Display fallback only: this must not choose the power operation's T0 targets.
    last_connected: Option<DisplayModel>,
}

#[derive(Default)]
struct Shared {
    power_requested: AtomicBool,
    latest: Mutex<Published>,
    restart_at: Mutex<Option<Instant>>,
    sender_closed: Mutex<Option<Arc<AtomicBool>>>,
    handoff: Mutex<Option<crate::paths::RestartHandoffWrite>>,
}

pub(in crate::run) struct ExitUiControl(Arc<Shared>);

pub(in crate::run) struct ExitUiRuntime {
    shared: Arc<Shared>,
    frozen: Option<PowerSnapshot>,
}

pub(in crate::run) fn channel() -> (ExitUiControl, ExitUiRuntime) {
    let shared = Arc::new(Shared::default());
    (
        ExitUiControl(Arc::clone(&shared)),
        ExitUiRuntime {
            shared,
            frozen: None,
        },
    )
}

impl ExitUiControl {
    pub(in crate::run) fn snapshot(&self) -> Option<ExitSnapshot> {
        self.0.latest.lock().ok()?.latest.clone()
    }

    pub(in crate::run) fn power_off(&self) -> Result<(), ActionRejected> {
        self.0.power_requested.store(true, Ordering::Release);
        Ok(())
    }

    pub(in crate::run) fn request_restart(&self) {
        if let Ok(mut at) = self.0.restart_at.lock() {
            at.get_or_insert_with(Instant::now);
        }
    }

    pub(in crate::run) fn restart_at(&self) -> Option<Instant> {
        *self.0.restart_at.lock().ok()?
    }

    #[cfg(test)]
    pub(in crate::run) fn select_restart_at(&self, at: Instant) {
        *self.0.restart_at.lock().expect("test restart clock") = Some(at);
    }

    pub(in crate::run) fn take_handoff(&self) -> Option<crate::paths::RestartHandoffWrite> {
        self.0.handoff.lock().ok()?.take()
    }

    pub(in crate::run) fn sender_closed(&self) -> bool {
        self.0.sender_closed.lock().is_ok_and(|signal| {
            signal
                .as_ref()
                .is_none_or(|closed| closed.load(Ordering::Acquire))
        })
    }
}

impl ExitUiRuntime {
    pub(in crate::run) fn prepare_handoff(&self, handoff: crate::paths::RestartHandoffWrite) {
        if self.shared.restart_at.lock().is_ok_and(|at| at.is_some())
            && let Ok(mut prepared) = self.shared.handoff.lock()
        {
            *prepared = Some(handoff);
        }
    }

    pub(in crate::run) fn power_requested(&self) -> bool {
        self.shared.power_requested.load(Ordering::Acquire)
    }

    pub(in crate::run) fn sender_signal(&self, signal: Option<Arc<AtomicBool>>) {
        if let Ok(mut current) = self.shared.sender_closed.lock() {
            *current = signal;
        }
    }

    pub(in crate::run) fn freeze(&mut self, snapshot: PowerSnapshot) {
        if self.frozen.is_none() {
            self.frozen = Some(snapshot);
        }
    }

    /// A stopped reader cannot leave a requested shutdown waiting for more reports.
    pub(in crate::run) fn unavailable(&self, current: DisplayModel) {
        if let Ok(mut latest) = self.shared.latest.lock() {
            if let Some(previous) = latest.latest.as_mut()
                && matches!(previous.stage, ExitStage::Complete | ExitStage::Failed)
            {
                previous.can_power_off = false;
                return;
            }
            let display = self
                .frozen
                .as_ref()
                .map(|f| &f.display)
                .or(latest.last_connected.as_ref())
                .unwrap_or(&current)
                .clone();
            let failed_rows: Vec<_> = display
                .devices
                .iter()
                .enumerate()
                .filter_map(|(index, row)| (row.connection == Connection::Dongle).then_some(index))
                .collect();
            let stage = if !self.power_requested() {
                ExitStage::Idle
            } else if failed_rows.is_empty() {
                ExitStage::Complete
            } else {
                ExitStage::Failed
            };
            latest.latest = Some(ExitSnapshot {
                can_power_off: false,
                stage,
                display,
                failed_rows,
            });
        }
    }

    pub(in crate::run) fn publish(
        &self,
        can_power_off: bool,
        current: DisplayModel,
        result: Option<&ExitResult>,
    ) {
        let last_connected = (self.frozen.is_none()
            && can_power_off
            && current
                .devices
                .iter()
                .any(|row| row.connection == Connection::Dongle))
        .then(|| current.clone());
        let mut display = self.frozen.as_ref().map_or(current, |s| s.display.clone());
        let mut failed_rows = Vec::new();
        if let Some(result) = result {
            for failure in result.failures.iter().flatten() {
                let index = self.frozen.as_ref().and_then(|snapshot| {
                    snapshot.row_actions.iter().position(|action| {
                        matches!(action, Some(PowerAction::Off { slot, conn })
                            if *slot == failure.target.slot && *conn == failure.conn)
                    })
                });
                let index = index.unwrap_or_else(|| {
                    // Missing display metadata must not hide a failed connection.
                    let index = display.devices.len();
                    display.devices.push(DeviceRow {
                        identify_stalled: false,
                        position_estimated: false,
                        standby: false,
                        tracking_loss_ms: None,
                        label: Default::default(),
                        serial: None,
                        connection: Connection::Dongle,
                        battery: None,
                        state: None,
                        firmware: None,
                        host: false,
                    });
                    index
                });
                failed_rows.push(index);
            }
            failed_rows.sort_unstable();
        }
        let stage = match result {
            Some(result) if result.all_off() => ExitStage::Complete,
            Some(_) => ExitStage::Failed,
            None if self.power_requested() => ExitStage::Powering,
            None => ExitStage::Idle,
        };
        if let Ok(mut latest) = self.shared.latest.lock() {
            if let Some(last_connected) = last_connected {
                latest.last_connected = Some(last_connected);
            }
            latest.latest = Some(ExitSnapshot {
                can_power_off,
                stage,
                display,
                failed_rows,
            });
        }
    }
}

#[cfg(test)]
mod tests;
