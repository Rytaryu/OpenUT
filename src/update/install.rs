//! Pure preconditions and integrity checks for user-requested installer updates.

use sha2::{Digest, Sha256};

use super::{parse_digest, provenance::ProvenanceFailure};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InstallContext {
    pub steamvr_running: bool,
    pub pairing_open: bool,
    pub setup_active: bool,
    pub power_active: bool,
    pub updating: bool,
    pub cancelling: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockReason {
    SteamVr,
    Pairing,
    Setup,
    Power,
    Updating,
    Cancelling,
}

pub fn may_install(context: InstallContext) -> Result<(), BlockReason> {
    for (blocked, reason) in [
        (context.steamvr_running, BlockReason::SteamVr),
        (context.pairing_open, BlockReason::Pairing),
        (context.setup_active, BlockReason::Setup),
        (context.power_active, BlockReason::Power),
        (context.cancelling, BlockReason::Cancelling),
        (context.updating, BlockReason::Updating),
    ] {
        if blocked {
            return Err(reason);
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallFailure {
    Blocked(BlockReason),
    CannotPlace,
    Download,
    InvalidFile,
    Provenance(ProvenanceFailure),
    Cancelled,
}

impl InstallFailure {
    pub fn log_line(self) -> String {
        match self {
            Self::Provenance(reason) => {
                format!(
                    "更新　来歴の証明を確認できませんでした　{}",
                    reason.log_category()
                )
            }
            _ => format!("更新　失敗　{}", self.log_category()),
        }
    }

    /// Fixed log categories keep filesystem paths, URLs and OS messages private.
    pub fn log_category(self) -> &'static str {
        match self {
            Self::Blocked(_) => "操作中",
            Self::CannotPlace => "置けない",
            Self::Download => "ダウンロードできない",
            Self::InvalidFile => "ファイルが正しくない",
            Self::Provenance(reason) => reason.log_category(),
            Self::Cancelled => "やめた",
        }
    }
}

/// Streaming SHA-256 calculation; callers supply the exact bytes they persist.
#[derive(Default)]
pub struct ArchiveHash(Sha256);

impl ArchiveHash {
    pub fn add(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

pub fn verify_checksum(
    actual: [u8; 32],
    expected_digest: [u8; 32],
    checksum: &[u8],
) -> Result<(), InstallFailure> {
    let prefix = checksum.get(..64).ok_or(InstallFailure::InvalidFile)?;
    let expected = std::str::from_utf8(prefix)
        .ok()
        .and_then(parse_digest)
        .ok_or(InstallFailure::InvalidFile)?;
    if actual != expected_digest || actual != expected {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
