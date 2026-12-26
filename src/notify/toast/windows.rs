use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use openut_core::notice::Notice;
use tauri_winrt_notification::{IconCrop, Toast};

use super::{Logo, ToastIdentity, toast_identity, toast_text};
use crate::notify::NoticeSink;
use crate::paths::replace_file;

/// Windows delivery for the watcher. Construct only when desktop notifications are enabled.
pub struct DesktopToast {
    identity: ToastIdentity,
    tracking_wait_s: u64,
    fault_icon: Option<PathBuf>,
    ok_icon: Option<PathBuf>,
    battery_icon: Option<PathBuf>,
}

impl DesktopToast {
    pub fn new(tracking_wait_s: u64, icons: Option<&Path>) -> Self {
        Self {
            identity: toast_identity(
                crate::installer_io::is_installed(),
                Toast::POWERSHELL_APP_ID,
            ),
            tracking_wait_s,
            fault_icon: prepare_logo(icons, Logo::Fault),
            ok_icon: prepare_logo(icons, Logo::Ok),
            battery_icon: prepare_logo(icons, Logo::Battery),
        }
    }
}

impl NoticeSink for DesktopToast {
    fn push(&mut self, notice: &Notice) -> io::Result<()> {
        let Some(text) = toast_text(
            crate::language::current(),
            notice,
            self.tracking_wait_s,
            self.identity,
        ) else {
            return Ok(());
        };
        let mut toast = Toast::new(text.app_id).title(&text.title);
        if let Some(body) = &text.body {
            toast = toast.text1(body);
        }
        if let Some(attribution) = text.attribution {
            toast = toast.text2(attribution);
        }
        let icon = match text.logo {
            Logo::Ok => &self.ok_icon,
            Logo::Fault => &self.fault_icon,
            Logo::Battery => &self.battery_icon,
        };
        if let Some(icon) = icon {
            toast = toast.icon(icon, IconCrop::Square, "");
        }
        toast.show().map_err(io::Error::other)
    }
}

fn prepare_logo(icons: Option<&Path>, logo: Logo) -> Option<PathBuf> {
    let (name, bytes) = logo.asset();
    icons.and_then(|dir| prepare_icon(dir, name, bytes))
}

fn prepare_icon(dir: &Path, name: &str, image: &[u8]) -> Option<PathBuf> {
    let path = std::path::absolute(dir.join(name)).ok()?;
    // WinRT notification images must be absolute local paths without a UNC prefix.
    if !matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
    {
        return None;
    }
    if !fs::read(&path).is_ok_and(|contents| contents == image) {
        replace_file(&path, image).ok()?;
    }
    Some(path)
}
