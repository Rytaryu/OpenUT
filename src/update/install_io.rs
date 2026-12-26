//! Bounded, verified installer downloads, with replaceable network input.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use semver::Version;

use super::install::{ArchiveHash, InstallContext, InstallFailure, may_install, verify_checksum};
use super::provenance::{self, BUNDLE_LIMIT, ProvenanceFailure, TRUSTED_ROOT};
use super::{CHECKSUM_LIMIT, DownloadAsset, INSTALLER_LIMIT, InstallAssets};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DownloadPolicy {
    pub https_only: bool,
    pub max_redirects: u32,
    pub connect_timeout: Duration,
    pub response_timeout: Duration,
    pub body_timeout: Duration,
    pub per_read_timeout: Duration,
}

pub const fn download_policy() -> DownloadPolicy {
    DownloadPolicy {
        https_only: true,
        max_redirects: 10,
        connect_timeout: Duration::from_secs(10),
        response_timeout: Duration::from_secs(30),
        body_timeout: Duration::from_secs(30 * 60),
        per_read_timeout: Duration::from_secs(30),
    }
}

pub trait DownloadTransport: Send {
    fn open(
        &mut self,
        asset: &DownloadAsset,
        policy: DownloadPolicy,
    ) -> Result<Box<dyn Read + Send>, InstallFailure>;
}

pub enum DownloadEvent {
    Progress { read: u64, total: u64 },
    Preparing,
    ProvenanceVerified,
    Ready(PreparedUpdate),
    Failed(InstallFailure),
}

pub struct DownloadHandle {
    cancel: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    events: Receiver<DownloadEvent>,
}

impl DownloadHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub fn try_event(&self) -> Option<DownloadEvent> {
        self.events.try_recv().ok()
    }
}

/// An uncommitted result owns only its verified setup and checksum files.
pub struct PreparedUpdate {
    version: String,
    installer: PathBuf,
    checksum: PathBuf,
    committed: bool,
}

impl PreparedUpdate {
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn installer(&self) -> &Path {
        &self.installer
    }

    /// Recheck the current operation/process snapshot before handing off to setup.
    pub fn commit(mut self, context: InstallContext) -> Result<ReadyUpdate, InstallFailure> {
        may_install(context).map_err(InstallFailure::Blocked)?;
        self.committed = true;
        Ok(ReadyUpdate {
            installer: self.installer.clone(),
            version: self.version.clone(),
        })
    }
}

impl Drop for PreparedUpdate {
    fn drop(&mut self) {
        if !self.committed {
            remove_known_file(&self.installer);
            remove_known_file(&self.checksum);
        }
    }
}

pub struct ReadyUpdate {
    pub installer: PathBuf,
    pub version: String,
}

#[cfg(windows)]
pub fn start_download(
    version: String,
    assets: InstallAssets,
    updates_dir: PathBuf,
) -> DownloadHandle {
    start_download_with(
        version,
        assets,
        updates_dir,
        crate::update_io::HttpTransport,
    )
}

pub fn start_download_with(
    version: String,
    assets: InstallAssets,
    updates_dir: PathBuf,
    transport: impl DownloadTransport + 'static,
) -> DownloadHandle {
    start_download_with_verifier(version, assets, updates_dir, transport, provenance::verify)
}

fn start_download_with_verifier(
    version: String,
    assets: InstallAssets,
    updates_dir: PathBuf,
    mut transport: impl DownloadTransport + 'static,
    verify: impl FnOnce(&str, &[u8], [u8; 32], &str) -> Result<(), ProvenanceFailure> + Send + 'static,
) -> DownloadHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (sender, events) = mpsc::channel();
    let worker_cancel = Arc::clone(&cancel);
    let worker_finished = Arc::clone(&finished);
    std::thread::spawn(move || {
        let result = prepare_with_verifier(
            &version,
            &assets,
            &updates_dir,
            &mut transport,
            &worker_cancel,
            |event| {
                let _ = sender.send(event);
            },
            verify,
        );
        let event = match result {
            Ok(prepared) if !worker_cancel.load(Ordering::Acquire) => {
                DownloadEvent::Ready(prepared)
            }
            Ok(_) => DownloadEvent::Failed(InstallFailure::Cancelled),
            Err(failure) => DownloadEvent::Failed(failure),
        };
        let _ = sender.send(event);
        worker_finished.store(true, Ordering::Release);
    });
    DownloadHandle {
        cancel,
        finished,
        events,
    }
}

pub fn prepare_with(
    version: &str,
    assets: &InstallAssets,
    updates_dir: &Path,
    transport: &mut impl DownloadTransport,
    cancel: &AtomicBool,
    emit: impl FnMut(DownloadEvent),
) -> Result<PreparedUpdate, InstallFailure> {
    prepare_with_verifier(
        version,
        assets,
        updates_dir,
        transport,
        cancel,
        emit,
        provenance::verify,
    )
}

fn prepare_with_verifier(
    version: &str,
    assets: &InstallAssets,
    updates_dir: &Path,
    transport: &mut impl DownloadTransport,
    cancel: &AtomicBool,
    mut emit: impl FnMut(DownloadEvent),
    verify: impl FnOnce(&str, &[u8], [u8; 32], &str) -> Result<(), ProvenanceFailure>,
) -> Result<PreparedUpdate, InstallFailure> {
    validate_assets(version, assets)?;
    cancelled(cancel)?;
    fs::create_dir_all(updates_dir).map_err(|_| InstallFailure::CannotPlace)?;
    let metadata = fs::symlink_metadata(updates_dir).map_err(|_| InstallFailure::CannotPlace)?;
    if metadata.is_symlink() || !metadata.is_dir() {
        return Err(InstallFailure::CannotPlace);
    }
    clean_download_cache(updates_dir, true);
    let installer = updates_dir.join(&assets.installer.name);
    let checksum = updates_dir.join(&assets.checksum.name);
    let partial_installer = updates_dir.join(format!("{}.partial", assets.installer.name));
    let partial_checksum = updates_dir.join(format!("{}.partial", assets.checksum.name));
    let partial_provenance = updates_dir.join(format!("{}.partial", assets.provenance.name));
    let result = (|| {
        let actual = download_file(
            transport,
            &assets.installer,
            &partial_installer,
            cancel,
            |read| {
                emit(DownloadEvent::Progress {
                    read,
                    total: assets.installer.size,
                });
            },
        )?;
        download_file(
            transport,
            &assets.checksum,
            &partial_checksum,
            cancel,
            |_| {},
        )?;
        cancelled(cancel)?;
        let checksum_bytes = read_small(&partial_checksum, CHECKSUM_LIMIT)?;
        verify_checksum(actual, assets.digest, &checksum_bytes)?;
        download_file(
            transport,
            &assets.provenance,
            &partial_provenance,
            cancel,
            |_| {},
        )?;
        let bundle = read_small(&partial_provenance, BUNDLE_LIMIT)?;
        cancelled(cancel)?;
        catch_unwind(AssertUnwindSafe(|| {
            verify(TRUSTED_ROOT, &bundle, actual, version)
        }))
        .unwrap_or(Err(ProvenanceFailure::Component))
        .map_err(InstallFailure::Provenance)?;
        cancelled(cancel)?;
        emit(DownloadEvent::ProvenanceVerified);
        emit(DownloadEvent::Preparing);
        cancelled(cancel)?;
        fs::rename(&partial_checksum, &checksum).map_err(|_| InstallFailure::CannotPlace)?;
        fs::rename(&partial_installer, &installer).map_err(|_| InstallFailure::CannotPlace)?;
        cancelled(cancel)?;
        Ok(())
    })();
    remove_known_file(&partial_installer);
    remove_known_file(&partial_checksum);
    remove_known_file(&partial_provenance);
    match result {
        Ok(()) => Ok(PreparedUpdate {
            version: version.to_owned(),
            installer,
            checksum,
            committed: false,
        }),
        Err(failure) => {
            remove_known_file(&installer);
            remove_known_file(&checksum);
            Err(failure)
        }
    }
}

fn valid_version(version: &str) -> bool {
    Version::parse(version).is_ok_and(|value| value.build.is_empty())
}

fn validate_assets(version: &str, assets: &InstallAssets) -> Result<(), InstallFailure> {
    let installer_name = format!("OpenUT-{version}-windows-x64-setup.exe");
    let checksum_name = format!("{installer_name}.sha256");
    let provenance_name = format!("{installer_name}.sigstore.json");
    let prefix = format!("https://github.com/Rytaryu/OpenUT/releases/download/v{version}/");
    if !valid_version(version)
        || assets.installer.name != installer_name
        || assets.checksum.name != checksum_name
        || assets.provenance.name != provenance_name
        || assets.installer.url != format!("{prefix}{installer_name}")
        || assets.checksum.url != format!("{prefix}{checksum_name}")
        || assets.provenance.url != format!("{prefix}{provenance_name}")
        || !(1..=INSTALLER_LIMIT).contains(&assets.installer.size)
        || !(1..=CHECKSUM_LIMIT).contains(&assets.checksum.size)
        || !(1..=BUNDLE_LIMIT).contains(&assets.provenance.size)
    {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(())
}

fn read_small(path: &Path, limit: u64) -> Result<Vec<u8>, InstallFailure> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| InstallFailure::InvalidFile)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| InstallFailure::InvalidFile)?;
    if bytes.len() as u64 > limit {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(bytes)
}

fn cancelled(cancel: &AtomicBool) -> Result<(), InstallFailure> {
    if cancel.load(Ordering::Acquire) {
        Err(InstallFailure::Cancelled)
    } else {
        Ok(())
    }
}

fn remove_known_file(path: &Path) {
    if let Ok(metadata) = fs::symlink_metadata(path)
        && (metadata.is_file() || metadata.is_symlink())
    {
        let _ = fs::remove_file(path);
    }
}

fn known_download_name(name: &str, include_logs: bool) -> bool {
    if include_logs
        && let Some(version) = name
            .strip_prefix("setup-")
            .and_then(|name| name.strip_suffix(".log"))
    {
        return valid_version(version);
    }
    let name = name.strip_suffix(".partial").unwrap_or(name);
    let name = name
        .strip_suffix(".sha256")
        .or_else(|| name.strip_suffix(".sigstore.json"))
        .unwrap_or(name);
    name.strip_prefix("OpenUT-")
        .and_then(|name| name.strip_suffix("-windows-x64-setup.exe"))
        .is_some_and(valid_version)
}

fn clean_download_cache(directory: &Path, include_logs: bool) {
    let Ok(metadata) = fs::symlink_metadata(directory) else {
        return;
    };
    if metadata.is_symlink() || !metadata.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| known_download_name(name, include_logs))
        {
            remove_known_file(&entry.path());
        }
    }
}

/// Startup cleanup never delays startup on failures and leaves setup logs intact.
pub fn cleanup_after_update(directory: &Path) {
    clean_download_cache(directory, false);
}

fn download_file(
    transport: &mut impl DownloadTransport,
    asset: &DownloadAsset,
    destination: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<[u8; 32], InstallFailure> {
    cancelled(cancel)?;
    let mut reader = transport.open(asset, download_policy())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|_| InstallFailure::CannotPlace)?;
    let mut digest = ArchiveHash::default();
    let mut total = 0_u64;
    let mut buffer = [0_u8; 65_536];
    loop {
        cancelled(cancel)?;
        let length = reader
            .read(&mut buffer)
            .map_err(|_| InstallFailure::Download)?;
        if length == 0 {
            break;
        }
        total = total
            .checked_add(length as u64)
            .filter(|total| *total <= asset.size)
            .ok_or(InstallFailure::Download)?;
        file.write_all(&buffer[..length])
            .map_err(|_| InstallFailure::CannotPlace)?;
        digest.add(&buffer[..length]);
        progress(total);
    }
    cancelled(cancel)?;
    if total != asset.size {
        return Err(InstallFailure::Download);
    }
    file.flush().map_err(|_| InstallFailure::CannotPlace)?;
    Ok(digest.finish())
}

#[cfg(test)]
mod tests;
