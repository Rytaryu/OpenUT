//! Delivery of watcher notices outside the engine.

mod console;
mod message;
#[cfg(any(windows, test))]
pub(crate) mod steamvr;
#[cfg(any(windows, test))]
mod toast;

use std::io;

use openut_core::notice::Notice;

pub use console::Console;
#[cfg(any(windows, test))]
pub(crate) use console::notice_line;
pub use message::{NoticeText, fault_text};
#[cfg(windows)]
pub(crate) use steamvr::SteamVrNotice;
#[cfg(windows)]
pub use toast::DesktopToast;

pub trait NoticeSink {
    fn push(&mut self, notice: &Notice) -> io::Result<()>;
}
