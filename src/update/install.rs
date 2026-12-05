//! Pure preconditions for user-requested, side-by-side updates.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use semver::Version;
use sha2::{Digest, Sha256};

use super::parse_digest;

pub const ENTRY_LIMIT: usize = 10_000;
pub const EXPANDED_LIMIT: u64 = 1024 * 1024 * 1024;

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
    AlreadyExists,
    CannotPlace,
    Download,
    InvalidFile,
    Extract,
    Cancelled,
}

impl InstallFailure {
    /// Fixed log categories keep filesystem paths, URLs and OS messages private.
    pub fn log_category(self) -> &'static str {
        match self {
            Self::Blocked(_) => "操作中",
            Self::AlreadyExists => "同じ名前のフォルダーがある",
            Self::CannotPlace => "置けない",
            Self::Download => "ダウンロードできない",
            Self::InvalidFile => "ファイルが正しくない",
            Self::Extract => "展開できない",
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveEntry {
    pub name: String,
    pub size: u64,
    pub kind: EntryKind,
    /// Supplied by zip::ZipFile::enclosed_name before any entry is extracted.
    pub enclosed: bool,
}

/// Returns validated relative paths in exactly the input inventory order.
pub fn validate_inventory(
    version: &str,
    entries: &[ArchiveEntry],
) -> Result<Vec<PathBuf>, InstallFailure> {
    let parsed = Version::parse(version).map_err(|_| InstallFailure::InvalidFile)?;
    if !parsed.build.is_empty() || entries.len() > ENTRY_LIMIT {
        return Err(InstallFailure::InvalidFile);
    }
    let root = format!("OpenUT-{version}");
    let required = [
        format!("{root}/OpenUT.exe"),
        format!("{root}/openut/driver.vrdrivermanifest"),
        format!("{root}/VERSION.txt"),
    ];
    let mut found = [false; 3];
    let mut total = 0_u64;
    let mut names = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut paths = Vec::with_capacity(entries.len());
    for entry in entries {
        if !entry.enclosed
            || entry.kind == EntryKind::Symlink
            || entry.name.contains([':', '\\', '\0'])
            || (entry.kind == EntryKind::File && entry.name.ends_with('/'))
            || entry.name.chars().any(char::is_control)
        {
            return Err(InstallFailure::InvalidFile);
        }
        let name = entry.name.strip_suffix('/').unwrap_or(&entry.name);
        let components: Vec<_> = name.split('/').collect();
        if components.first().copied() != Some(root.as_str())
            || components.iter().any(|part| unsafe_component(part))
            || (entry.kind == EntryKind::File && components.len() == 1)
        {
            return Err(InstallFailure::InvalidFile);
        }
        let canonical = name.to_lowercase();
        if !names.insert(canonical.clone()) {
            return Err(InstallFailure::InvalidFile);
        }
        if entry.kind == EntryKind::File {
            files.insert(canonical);
        }
        total = total
            .checked_add(entry.size)
            .filter(|total| *total <= EXPANDED_LIMIT)
            .ok_or(InstallFailure::InvalidFile)?;
        for (index, required) in required.iter().enumerate() {
            if name == required && entry.kind == EntryKind::File {
                found[index] = true;
            }
        }
        paths.push(components.iter().collect());
    }
    // No file may also be a parent directory, including Windows case aliases.
    for name in &names {
        let mut prefix = name.as_str();
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            if files.contains(parent) {
                return Err(InstallFailure::InvalidFile);
            }
            prefix = parent;
        }
    }
    if !found.into_iter().all(|present| present) {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(paths)
}

fn unsafe_component(part: &str) -> bool {
    if part.is_empty() || part == "." || part == ".." || part.ends_with(['.', ' ']) {
        return true;
    }
    let base = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT"))
            && base.len() == 4
            && matches!(base.as_bytes()[3], b'1'..=b'9'))
}

pub fn verify_version_file(version: &str, bytes: &[u8]) -> Result<(), InstallFailure> {
    let text = std::str::from_utf8(bytes).map_err(|_| InstallFailure::InvalidFile)?;
    let lines: Vec<_> = text.lines().collect();
    if lines.first().copied() != Some(format!("OpenUT {version}").as_str())
        || lines.get(2).copied() != Some("種類 リリース")
    {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(())
}

pub fn verify_manifest(bytes: &[u8]) -> Result<(), InstallFailure> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| InstallFailure::InvalidFile)?;
    if value.get("name").and_then(serde_json::Value::as_str) != Some("openut") {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(())
}

/// Existing targets are always refused, regardless of their content or kind.
pub fn refuse_existing(exists: bool) -> Result<(), InstallFailure> {
    if exists {
        Err(InstallFailure::AlreadyExists)
    } else {
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallPaths {
    pub destination: PathBuf,
    pub partial: PathBuf,
    pub extracted_root: PathBuf,
}

pub fn install_paths(
    current_executable: &Path,
    version: &str,
) -> Result<InstallPaths, InstallFailure> {
    let parsed = Version::parse(version).map_err(|_| InstallFailure::InvalidFile)?;
    if !parsed.build.is_empty() {
        return Err(InstallFailure::InvalidFile);
    }
    let current = current_executable
        .parent()
        .ok_or(InstallFailure::CannotPlace)?;
    let parent = current.parent().unwrap_or(current);
    let root = format!("OpenUT-{version}");
    let partial = parent.join(format!("{root}.partial"));
    Ok(InstallPaths {
        destination: parent.join(&root),
        extracted_root: partial.join(&root),
        partial,
    })
}

#[cfg(test)]
mod tests;
