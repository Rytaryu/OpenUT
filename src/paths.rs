//! Paths for settings, private runtime data, summaries, and logs.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::tracker_names::TrackerNames;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppPaths {
    pub config: Option<PathBuf>,
    pub summary_dir: Option<PathBuf>,
    pub app_log_dir: Option<PathBuf>,
    pub tracker_names: Option<PathBuf>,
}

impl AppPaths {
    pub fn pose_compare_dir(&self) -> Option<PathBuf> {
        self.app_log_dir
            .as_ref()
            .map(|root| root.join("pose-compare"))
    }

    pub fn resolve(config_override: Option<&Path>, data_override: Option<&Path>) -> Self {
        let app_data = env::var_os("APPDATA");
        let local_data = env::var_os("LOCALAPPDATA");
        Self::from_roots(
            config_override,
            data_override,
            app_data.as_deref().map(Path::new),
            local_data.as_deref().map(Path::new),
        )
    }

    fn from_roots(
        config_override: Option<&Path>,
        data_override: Option<&Path>,
        app_data: Option<&Path>,
        local_data: Option<&Path>,
    ) -> Self {
        let config = config_override
            .map(Path::to_owned)
            .or_else(|| app_root(data_override, app_data).map(|root| root.join("config.toml")));
        let data = app_root(data_override, local_data);
        Self {
            config,
            summary_dir: data.as_ref().map(|root| root.join("summary")),
            app_log_dir: data.as_ref().map(|root| root.join("logs")),
            tracker_names: data.map(|root| root.join("tracker-names.json")),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackerNamesLoadNotice {
    Busy,
    Recreated,
    CorruptPreserved,
    ReadUnavailable,
}

impl TrackerNamesLoadNotice {
    pub fn message(self) -> &'static str {
        match self {
            Self::Busy => {
                "別の OpenUT がトラッカーの名前の表を使っています。先に起動した OpenUT を終了してください。"
            }
            Self::Recreated => {
                "トラッカーの名前の表が壊れているか、対応していない版です。元の表を退避し、新しい表を使います。"
            }
            Self::CorruptPreserved => {
                "壊れているか、対応していない版のトラッカーの名前の表を退避できませんでした。元の表を残します。"
            }
            Self::ReadUnavailable => "トラッカーの名前の表を読み込めませんでした。",
        }
    }
}

/// Storage for a single run's private tracker-name table.
pub struct TrackerNamesFile {
    path: Option<PathBuf>,
    lock: Option<File>,
    writable: bool,
}

impl TrackerNamesFile {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            lock: None,
            writable: true,
        }
    }

    pub fn load(&mut self) -> (TrackerNames, Option<TrackerNamesLoadNotice>) {
        let Some(path) = &self.path else {
            return (TrackerNames::default(), None);
        };
        if self.writable && self.lock.is_none() {
            match lock_tracker_names(path) {
                Ok(lock) => self.lock = Some(lock),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return (TrackerNames::default(), Some(TrackerNamesLoadNotice::Busy));
                }
                Err(_) => self.writable = false,
            }
        }
        let notice = match fs::read(path) {
            Ok(bytes) => match TrackerNames::from_json(&bytes) {
                Ok(names) => return (names, None),
                Err(_) => {
                    let mut bad_path = path.as_os_str().to_owned();
                    bad_path.push(".bad");
                    if !self.writable || fs::rename(path, bad_path).is_err() {
                        self.writable = false;
                        Some(TrackerNamesLoadNotice::CorruptPreserved)
                    } else {
                        Some(TrackerNamesLoadNotice::Recreated)
                    }
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(_) => {
                self.writable = false;
                Some(TrackerNamesLoadNotice::ReadUnavailable)
            }
        };
        let names = TrackerNames::default();
        if self.writable
            && let Ok(bytes) = names.to_json()
        {
            // No device has been given a name yet. If creating the table fails here,
            // its first use will retry and report any fallback.
            let _ = self.save(&bytes);
        }
        (names, notice)
    }

    pub fn save(&self, bytes: &[u8]) -> io::Result<()> {
        let Some(path) = self
            .path
            .as_deref()
            .filter(|_| self.writable && self.lock.is_some())
        else {
            return Err(io::Error::other("tracker name table is unavailable"));
        };
        replace_file(path, bytes)
    }
}

fn lock_tracker_names(path: &Path) -> io::Result<File> {
    if let Some(directory) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(directory)?;
    }
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(".lock");
    // The table is replaced atomically. Keep this same lock file for the whole run.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(sidecar)?;
    lock.try_lock().map_err(io::Error::from)?;
    Ok(lock)
}

fn app_root(override_path: Option<&Path>, env_path: Option<&Path>) -> Option<PathBuf> {
    override_path.map(Path::to_owned).or_else(|| {
        env_path
            .filter(|root| !root.as_os_str().is_empty())
            .map(|root| root.join("OpenUT"))
    })
}

static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

/// Writes beside the destination so a failed replacement leaves the old file intact.
pub(crate) fn replace_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    stage_file(path, contents)?.replace()
}

pub(crate) struct StagedFile {
    temporary: PathBuf,
    destination: PathBuf,
    replaced: bool,
}

impl StagedFile {
    pub(crate) fn replace(mut self) -> io::Result<()> {
        fs::rename(&self.temporary, &self.destination)?;
        self.replaced = true;
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if !self.replaced {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

/// Syncs a temporary file beside the destination before the caller rechecks its inputs.
pub(crate) fn stage_file(path: &Path, contents: &[u8]) -> io::Result<StagedFile> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid output path"))?;
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(directory)?;
    let (temporary, mut file) = loop {
        let index = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let mut candidate = name.to_os_string();
        candidate.push(format!(".tmp-{}-{index}", std::process::id()));
        let temporary = directory.join(candidate);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let staged = StagedFile {
        temporary,
        destination: path.to_owned(),
        replaced: false,
    };
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    written?;
    Ok(staged)
}

#[cfg(test)]
pub(crate) struct TestDirectory(pub(crate) PathBuf);

#[cfg(test)]
impl TestDirectory {
    pub(crate) fn new() -> io::Result<Self> {
        loop {
            let index = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
            let name = format!("openut-watch-test-{}-{index}", std::process::id());
            let path = env::temp_dir().join(name);
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_name_lock_survives_table_replacement_and_releases_on_drop() -> io::Result<()> {
        use openut_core::time::LogDate;
        use openut_dongle::decode::TrackerAddress;

        let directory = TestDirectory::new()?;
        let path = directory.0.join("tracker-names.json");
        let mut first = TrackerNamesFile::new(Some(path.clone()));
        let (mut table, notice) = first.load();
        assert_eq!(notice, None);
        let id = TrackerAddress::from_identifier([u8::MAX, u8::MAX, u8::MAX, 0, 1]);
        let day = LogDate::from_days_since_epoch(20_000).unwrap();
        assert_eq!(table.observe(id, day, |bytes| first.save(bytes)), Some(1));

        let mut second = TrackerNamesFile::new(Some(path.clone()));
        let (blocked, notice) = second.load();
        assert_eq!(notice, Some(TrackerNamesLoadNotice::Busy));
        assert!(blocked.is_empty());
        assert!(second.save(b"would replace the first run's table").is_err());
        assert!(fs::read(path)? == table.to_json().unwrap());
        drop(first);

        let (mut reloaded, notice) = second.load();
        assert_eq!(notice, None);
        assert_eq!(reloaded.len(), 1);
        assert_eq!(
            reloaded.observe(id, day, |_| panic!("unexpected write")),
            Some(1)
        );
        assert_eq!(reloaded.added_this_run(), 0);
        Ok(())
    }

    #[test]
    fn honors_each_environment_root_and_explicit_overrides() {
        let roaming = Some(Path::new("roaming"));
        let local = Some(Path::new("local"));
        let defaults = AppPaths::from_roots(None, None, roaming, local);
        assert_eq!(
            defaults.config,
            Some(Path::new("roaming").join("OpenUT/config.toml"))
        );
        assert_eq!(
            defaults.summary_dir,
            Some(Path::new("local").join("OpenUT/summary"))
        );
        assert_eq!(
            defaults.app_log_dir,
            Some(Path::new("local").join("OpenUT/logs"))
        );
        assert_eq!(
            defaults.tracker_names,
            Some(Path::new("local").join("OpenUT/tracker-names.json"))
        );

        let data = Some(Path::new("data"));
        let config = Some(Path::new("custom.toml"));
        let overrides = AppPaths::from_roots(config, data, roaming, local);
        assert_eq!(overrides.config.as_deref(), config);
        assert_eq!(
            overrides.summary_dir,
            Some(Path::new("data").join("summary"))
        );
        assert_eq!(overrides.app_log_dir, Some(Path::new("data").join("logs")));
        assert_eq!(
            overrides.tracker_names,
            Some(Path::new("data").join("tracker-names.json"))
        );
        assert_eq!(
            AppPaths::from_roots(None, data, None, None).config,
            Some(Path::new("data").join("config.toml"))
        );
    }

    #[test]
    fn missing_or_empty_environment_roots_do_not_infer_local_paths() {
        assert_eq!(
            AppPaths::from_roots(None, None, Some(Path::new("")), None),
            AppPaths {
                config: None,
                summary_dir: None,
                app_log_dir: None,
                tracker_names: None,
            }
        );
    }
}
