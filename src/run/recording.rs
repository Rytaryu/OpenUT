//! Bounded, nonblocking recording of the runtime input stream.

mod budget;
mod cleanup;
mod worker;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::capture::CaptureItem;
use openut_dongle::record::{Device, EndReason};
use openut_dongle::run::Stamp;
use worker::{Config, Finish, Input, Message, Notice};

pub(super) const PRIVATE_RECORDING_NOTICE: &str =
    "記録には個人の情報が入りうるので、人に渡すときは export --anonymize を使ってください。";

pub(super) struct Recording {
    sender: Option<SyncSender<Message>>,
    notices: Receiver<Notice>,
    completed: Receiver<()>,
    worker: Option<JoinHandle<()>>,
    ending: Arc<Mutex<Finish>>,
    cleanup_stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    pending_gap: u64,
    wait: Duration,
}

impl Recording {
    pub(super) fn open(local: &Path, at: Stamp, device: Device, hub: bool) -> io::Result<Self> {
        Self::open_with(local, at, device, hub, Config::default())
    }

    fn open_with(
        local: &Path,
        at: Stamp,
        device: Device,
        hub: bool,
        config: Config,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel(config.capacity);
        let (notice_sender, notices) = mpsc::channel();
        let (done, completed) = mpsc::channel();
        let ending = Arc::new(Mutex::new(Finish {
            at,
            reason: EndReason::Complete,
            gap: 0,
        }));
        let cleanup_stop = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let args = worker::Args {
            local: local.to_owned(),
            at,
            device,
            hub,
            receiver,
            notices: notice_sender,
            ending: Arc::clone(&ending),
            cleanup_stop: Arc::clone(&cleanup_stop),
            dropped: Arc::clone(&dropped),
            config: config.clone(),
        };
        // Files, locks and disk queries are confined to these IO workers.
        let worker = thread::Builder::new()
            .name("openut-record".to_owned())
            .spawn(move || {
                worker::run(args);
                let _ = done.send(());
            })?;
        Ok(Self {
            sender: Some(sender),
            notices,
            completed,
            worker: Some(worker),
            ending,
            cleanup_stop,
            dropped,
            pending_gap: 0,
            wait: config.finish_wait,
        })
    }

    pub(super) fn capture(&mut self, item: &CaptureItem, dropped: u64) {
        self.dropped.store(dropped, Ordering::Relaxed);
        let input = match item {
            CaptureItem::Report(raw) => Input::Report(raw.clone()),
            CaptureItem::Idle(at) => Input::Idle(*at),
        };
        let Some(sender) = &self.sender else {
            return;
        };
        match sender.try_send(Message {
            input,
            gap: self.pending_gap,
        }) {
            Ok(()) => self.pending_gap = 0,
            Err(TrySendError::Full(_)) => self.pending_gap = self.pending_gap.saturating_add(1),
            Err(TrySendError::Disconnected(_)) => {
                self.sender = None;
            }
        }
    }

    pub(super) fn set_dropped_reports(&self, count: u64) {
        self.dropped.store(count, Ordering::Relaxed);
    }
    pub(super) fn notices(&self) -> impl Iterator<Item = String> + '_ {
        self.notices.try_iter().map(Notice::line)
    }

    fn request_finish(&mut self, at: Stamp, reason: EndReason) {
        self.cleanup_stop.store(true, Ordering::Relaxed);
        *self
            .ending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Finish {
            at,
            reason,
            gap: self.pending_gap,
        };
        self.sender.take();
    }

    // Tests that read finalized files need the IO worker and its cleaner to
    // finish even if the runtime's bounded shutdown would detach them.
    #[cfg(test)]
    pub(super) fn finish_and_join(mut self, at: Stamp, reason: EndReason) -> Vec<String> {
        self.request_finish(at, reason);
        self.worker.take().unwrap().join().unwrap();
        self.notices().collect()
    }

    pub(super) fn finish(mut self, at: Stamp, reason: EndReason) -> Vec<String> {
        self.request_finish(at, reason);
        let completed = self.completed.recv_timeout(self.wait).is_ok();
        let mut lines: Vec<_> = self.notices().collect();
        if completed {
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        } else {
            lines.push("記録を閉じる待ち時間を過ぎたため、そのまま終了します。".to_owned());
        }
        lines
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.cleanup_stop.store(true, Ordering::Relaxed);
        self.sender.take();
        // Detaching a stalled IO operation leaves its lock owned by the workers.
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod integration_tests;
