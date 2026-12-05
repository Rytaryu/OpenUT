//! Bounded downloads and side-by-side extraction, with replaceable network input.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use super::install::{
    ArchiveEntry, ArchiveHash, EntryKind, InstallContext, InstallFailure, InstallPaths,
    install_paths, may_install, refuse_existing, validate_inventory, verify_checksum,
    verify_manifest, verify_version_file,
};
use super::{CHECKSUM_LIMIT, DownloadAsset, InstallAssets, ZIP_LIMIT};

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

/// Dropping an abandoned result removes only this update's exact staging directory.
pub struct PreparedUpdate {
    version: String,
    paths: InstallPaths,
    committed: bool,
}

impl PreparedUpdate {
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn destination(&self) -> &Path {
        &self.paths.destination
    }

    /// Called on the UI thread after obtaining a fresh operation/process snapshot.
    pub fn commit(mut self, context: InstallContext) -> Result<ReadyUpdate, InstallFailure> {
        may_install(context).map_err(InstallFailure::Blocked)?;
        refuse_existing(path_exists(&self.paths.destination)?)?;
        fs::rename(&self.paths.extracted_root, &self.paths.destination)
            .map_err(|_| InstallFailure::Extract)?;
        self.committed = true;
        let _ = fs::remove_dir(&self.paths.partial);
        Ok(ReadyUpdate {
            directory: self.paths.destination.clone(),
            version: self.version.clone(),
        })
    }
}

impl Drop for PreparedUpdate {
    fn drop(&mut self) {
        if !self.committed {
            remove_exact_partial(&self.paths.partial);
        }
    }
}

pub struct ReadyUpdate {
    pub directory: PathBuf,
    pub version: String,
}

#[cfg(windows)]
pub fn start_download(
    version: String,
    assets: InstallAssets,
    current_executable: PathBuf,
    updates_dir: PathBuf,
) -> DownloadHandle {
    start_download_with(
        version,
        assets,
        current_executable,
        updates_dir,
        crate::update_io::HttpTransport,
    )
}

pub fn start_download_with(
    version: String,
    assets: InstallAssets,
    current_executable: PathBuf,
    updates_dir: PathBuf,
    mut transport: impl DownloadTransport + 'static,
) -> DownloadHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (sender, events) = mpsc::channel();
    let worker_cancel = Arc::clone(&cancel);
    let worker_finished = Arc::clone(&finished);
    std::thread::spawn(move || {
        let result = prepare_with(
            &version,
            &assets,
            &current_executable,
            &updates_dir,
            &mut transport,
            &worker_cancel,
            |event| {
                let _ = sender.send(event);
            },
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
    current_executable: &Path,
    updates_dir: &Path,
    transport: &mut impl DownloadTransport,
    cancel: &AtomicBool,
    mut emit: impl FnMut(DownloadEvent),
) -> Result<PreparedUpdate, InstallFailure> {
    let paths = install_paths(current_executable, version)?;
    // This precedes every network call and every write, even cleaning old partials.
    refuse_existing(path_exists(&paths.destination)?)?;
    validate_assets(version, assets)?;
    cancelled(cancel)?;
    fs::create_dir_all(updates_dir).map_err(|_| InstallFailure::CannotPlace)?;
    clean_download_cache(updates_dir)?;
    remove_exact_partial(&paths.partial);
    fs::create_dir(&paths.partial).map_err(|_| InstallFailure::CannotPlace)?;
    let zip_path = updates_dir.join(format!("{}.partial", assets.zip.name));
    let checksum_path = updates_dir.join(format!("{}.partial", assets.checksum.name));
    let result = (|| {
        let actual = download_file(transport, &assets.zip, &zip_path, cancel, |read| {
            emit(DownloadEvent::Progress {
                read,
                total: assets.zip.size,
            });
        })?;
        download_file(transport, &assets.checksum, &checksum_path, cancel, |_| {})?;
        cancelled(cancel)?;
        let checksum = fs::read(&checksum_path).map_err(|_| InstallFailure::Download)?;
        verify_checksum(actual, assets.digest, &checksum)?;
        emit(DownloadEvent::Preparing);
        extract_archive(version, &zip_path, &paths.partial, cancel)?;
        cancelled(cancel)?;
        let version_bytes = read_small(&paths.extracted_root.join("VERSION.txt"), 4096)?;
        verify_version_file(version, &version_bytes)?;
        let manifest = read_small(
            &paths.extracted_root.join("openut/driver.vrdrivermanifest"),
            65_536,
        )?;
        verify_manifest(&manifest)?;
        Ok(())
    })();
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_file(&checksum_path);
    match result {
        Ok(()) => Ok(PreparedUpdate {
            version: version.to_owned(),
            paths,
            committed: false,
        }),
        Err(failure) => {
            remove_exact_partial(&paths.partial);
            Err(failure)
        }
    }
}

fn validate_assets(version: &str, assets: &InstallAssets) -> Result<(), InstallFailure> {
    let zip_name = format!("OpenUT-{version}-windows-x64.zip");
    let checksum_name = format!("{zip_name}.sha256");
    let prefix = format!("https://github.com/Rytaryu/OpenUT/releases/download/v{version}/");
    if assets.zip.name != zip_name
        || assets.checksum.name != checksum_name
        || assets.zip.url != format!("{prefix}{zip_name}")
        || assets.checksum.url != format!("{prefix}{checksum_name}")
        || !(1..=ZIP_LIMIT).contains(&assets.zip.size)
        || !(1..=CHECKSUM_LIMIT).contains(&assets.checksum.size)
    {
        return Err(InstallFailure::InvalidFile);
    }
    Ok(())
}

fn path_exists(path: &Path) -> Result<bool, InstallFailure> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(InstallFailure::CannotPlace),
    }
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

fn remove_exact_partial(path: &Path) {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.is_symlink() || metadata.is_file() {
            let _ = fs::remove_file(path);
        } else if metadata.is_dir() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn clean_download_cache(directory: &Path) -> Result<(), InstallFailure> {
    for entry in fs::read_dir(directory).map_err(|_| InstallFailure::CannotPlace)? {
        let entry = entry.map_err(|_| InstallFailure::CannotPlace)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with("OpenUT-")
            && (name.ends_with(".zip")
                || name.ends_with(".zip.partial")
                || name.ends_with(".zip.sha256.partial"))
        {
            let metadata =
                fs::symlink_metadata(entry.path()).map_err(|_| InstallFailure::CannotPlace)?;
            if metadata.is_file() || metadata.is_symlink() {
                fs::remove_file(entry.path()).map_err(|_| InstallFailure::CannotPlace)?;
            }
        }
    }
    Ok(())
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

fn extract_archive(
    version: &str,
    zip_path: &Path,
    directory: &Path,
    cancel: &AtomicBool,
) -> Result<(), InstallFailure> {
    let mut archive =
        zip::ZipArchive::new(File::open(zip_path).map_err(|_| InstallFailure::InvalidFile)?)
            .map_err(|_| InstallFailure::InvalidFile)?;
    if archive.len() > super::install::ENTRY_LIMIT {
        return Err(InstallFailure::InvalidFile);
    }
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|_| InstallFailure::InvalidFile)?;
        if entry.encrypted() {
            return Err(InstallFailure::InvalidFile);
        }
        entries.push(ArchiveEntry {
            name: entry
                .name()
                .map_err(|_| InstallFailure::InvalidFile)?
                .into_owned(),
            size: entry.size(),
            kind: if entry.is_symlink() {
                EntryKind::Symlink
            } else if entry.is_dir() {
                EntryKind::Directory
            } else {
                EntryKind::File
            },
            enclosed: entry.enclosed_name().is_some(),
        });
    }
    let paths = validate_inventory(version, &entries)?;
    // The complete inventory has been accepted before opening any output file.
    for (index, path) in paths.iter().enumerate() {
        cancelled(cancel)?;
        let entry_info = &entries[index];
        let output = directory.join(path);
        if entry_info.kind == EntryKind::Directory {
            fs::create_dir_all(output).map_err(|_| InstallFailure::Extract)?;
            continue;
        }
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent).map_err(|_| InstallFailure::Extract)?;
        }
        let mut entry = archive
            .by_index(index)
            .map_err(|_| InstallFailure::InvalidFile)?;
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
            .map_err(|_| InstallFailure::Extract)?;
        let mut read = 0_u64;
        let mut buffer = [0_u8; 65_536];
        loop {
            cancelled(cancel)?;
            let length = entry
                .read(&mut buffer)
                .map_err(|_| InstallFailure::InvalidFile)?;
            if length == 0 {
                break;
            }
            read = read
                .checked_add(length as u64)
                .filter(|read| *read <= entry_info.size)
                .ok_or(InstallFailure::InvalidFile)?;
            target
                .write_all(&buffer[..length])
                .map_err(|_| InstallFailure::Extract)?;
        }
        if read != entry_info.size {
            return Err(InstallFailure::InvalidFile);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
