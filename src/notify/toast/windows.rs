use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use openut_core::notice::Notice;
use openut_core::rules::{RuleId, Step};
use tauri_winrt_notification::{IconCrop, Toast};

use super::toast_text;
use crate::notify::NoticeSink;
use crate::paths::replace_file;

const FAULT_ICON: &[u8] = include_bytes!("../../../docs/design/ui/icons/toast-fault-96.png");
const OK_ICON: &[u8] = include_bytes!("../../../docs/design/ui/icons/toast-ok-96.png");

/// Windows delivery for the watcher. Construct only when desktop notifications are enabled.
pub struct DesktopToast {
    tracking_wait_s: u64,
    fault_icon: Option<PathBuf>,
    ok_icon: Option<PathBuf>,
}

impl DesktopToast {
    pub fn new(tracking_wait_s: u64, icons: Option<&Path>) -> Self {
        Self {
            tracking_wait_s,
            fault_icon: icons.and_then(|dir| prepare_icon(dir, "toast-fault-96.png", FAULT_ICON)),
            ok_icon: icons.and_then(|dir| prepare_icon(dir, "toast-ok-96.png", OK_ICON)),
        }
    }
}

impl NoticeSink for DesktopToast {
    fn push(&mut self, notice: &Notice) -> io::Result<()> {
        let Some(text) = toast_text(notice, self.tracking_wait_s, true) else {
            return Ok(());
        };
        let mut toast = Toast::new(Toast::POWERSHELL_APP_ID).title(&text.title);
        if let Some(body) = &text.body {
            toast = toast.text1(body);
        }
        if let Some(attribution) = text.attribution {
            toast = toast.text2(attribution);
        }
        let icon = if notice.rule == RuleId::R1 && notice.step == Step::Resolved {
            &self.ok_icon
        } else {
            &self.fault_icon
        };
        if let Some(icon) = icon {
            toast = toast.icon(icon, IconCrop::Square, "");
        }
        toast.show().map_err(io::Error::other)
    }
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
