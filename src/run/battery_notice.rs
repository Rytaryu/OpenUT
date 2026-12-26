//! Deliver the notices of the integrated runtime: a low battery, and a tracker
//! that switched itself off after a long loss.

#[cfg(any(windows, test))]
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(any(windows, test))]
use openut_core::notice::{Channel, Notice};
#[cfg(any(windows, test))]
use openut_core::rules::RuleId;
#[cfg(any(windows, test))]
use openut_dongle::record::TrackerLabel;

use crate::config::{NotifyConfig, WatchConfig};
#[cfg(any(windows, test))]
use crate::notify::NoticeSink;
#[cfg(any(windows, test))]
use crate::steamvr::client::ClientState;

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

/// Whether a tracker that switches itself off now is announced in VR (N2). Its
/// position is still being estimated, so only a user in the headset needs it.
#[cfg(any(windows, test))]
pub(super) fn standby_notices_allowed(
    switches: NotifyConfig,
    vr: Option<ClientState>,
    creating_map: bool,
) -> bool {
    switches.steamvr
        && !creating_map
        && vr.is_some_and(|state| state.connected && state.hmd_worn == Some(true))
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
    let (name, percent) = if notice.rule == RuleId::N2 {
        ("スタンバイの通知", String::new())
    } else {
        let percent = notice
            .battery_percent
            .map_or_else(|| "不明".to_owned(), |percent| format!("{percent}%"));
        ("電池の通知", format!("　残り {percent}"))
    };
    let others = if notice.other_count > 0 {
        format!("　ほか {} 件", notice.other_count)
    } else {
        String::new()
    };
    (
        format!("{name}: トラッカー {tracker}{percent}{others}　出し先 {outlet}"),
        result,
    )
}

#[cfg(test)]
mod tests;
