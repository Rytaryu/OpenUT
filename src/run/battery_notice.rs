//! Deliver the low-battery notices of the integrated runtime.

#[cfg(any(windows, test))]
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(any(windows, test))]
use openut_core::notice::{Channel, Notice};
#[cfg(any(windows, test))]
use openut_dongle::record::TrackerLabel;

use crate::config::{NotifyConfig, WatchConfig};
#[cfg(any(windows, test))]
use crate::notify::NoticeSink;

/// The notification switches shared by the settings screen and the running loop.
/// The screen saves a choice before setting it here, and the loop reads it for
/// each notice, so a change needs no restart.
#[derive(Clone)]
pub struct NotifyControl(Arc<Switches>);

struct Switches {
    steamvr: AtomicBool,
    desktop: AtomicBool,
}

impl NotifyControl {
    pub fn open(config_path: Option<&Path>) -> Self {
        let paths = crate::paths::AppPaths::resolve(config_path, None);
        Self::new(WatchConfig::read(paths.config.as_deref()).0.notify)
    }

    pub(super) fn new(notify: NotifyConfig) -> Self {
        Self(Arc::new(Switches {
            steamvr: AtomicBool::new(notify.steamvr),
            desktop: AtomicBool::new(notify.desktop),
        }))
    }

    pub fn set(&self, notify: NotifyConfig) {
        self.0.steamvr.store(notify.steamvr, Ordering::Relaxed);
        self.0.desktop.store(notify.desktop, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> NotifyConfig {
        NotifyConfig {
            steamvr: self.0.steamvr.load(Ordering::Relaxed),
            desktop: self.0.desktop.load(Ordering::Relaxed),
        }
    }
}

/// Show one notice where the engine sent it, or nowhere if that switch is off.
/// The returned line records the result with the tracker's anonymous name.
#[cfg(any(windows, test))]
pub(super) fn deliver(
    notice: &Notice,
    tracker: Option<TrackerLabel>,
    switches: NotifyConfig,
    vr: Option<&mut dyn NoticeSink>,
    desktop: &mut dyn NoticeSink,
) -> (String, io::Result<()>) {
    let (outlet, result) = match notice.channel {
        Some(Channel::Vr) if switches.steamvr => {
            ("VR", vr.map_or(Ok(()), |sink| sink.push(notice)))
        }
        Some(Channel::Desktop) if switches.desktop => ("デスクトップ", desktop.push(notice)),
        _ => ("なし（設定でオフ）", Ok(())),
    };
    let tracker = tracker.map_or('?', super::pipeline::safe_label);
    let percent = notice
        .battery_percent
        .map_or_else(|| "不明".to_owned(), |percent| format!("{percent}%"));
    let others = if notice.other_count > 0 {
        format!("　ほか {} 件", notice.other_count)
    } else {
        String::new()
    };
    (
        format!("電池の通知: トラッカー {tracker}　残り {percent}{others}　出し先 {outlet}"),
        result,
    )
}

#[cfg(test)]
mod tests;
