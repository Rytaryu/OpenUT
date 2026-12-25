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
    pub estimate_prior: Option<PathBuf>,
}

impl AppPaths {
    /// Where the images of desktop notifications are written.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn toast_icon_dir(&self) -> Option<PathBuf> {
        self.app_log_dir
            .as_deref()
            .and_then(Path::parent)
            .map(|root| root.join("icons"))
    }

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
            estimate_prior: app_root(data_override, app_data)
                .map(|root| root.join("estimate-prior.json")),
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
            Self::Busy => "OpenUTはすでに起動しています",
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

/// Leaves `path` in the state in which its deletion has begun but its name is
/// still listed. Every open then fails with `PermissionDenied`, until the
/// returned handle is dropped and the deletion completes.
#[cfg(all(test, windows))]
pub(crate) fn hold_pending_deletion(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let delete_on_close = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path)?;
    // A separate open, not try_clone, keeps the file alive past the deletion.
    let held = File::open(path)?;
    drop(delete_on_close);
    let error = File::open(path).expect_err("the deletion must be pending");
    assert_eq!(error.raw_os_error(), Some(5));
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    Ok(held)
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
        assert_eq!(
            defaults.estimate_prior,
            Some(Path::new("roaming").join("OpenUT/estimate-prior.json"))
        );
        assert_eq!(
            AppPaths::from_roots(
                Some(Path::new("elsewhere/custom.toml")),
                None,
                roaming,
                local
            )
            .estimate_prior,
            defaults.estimate_prior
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
            overrides.estimate_prior,
            Some(Path::new("data").join("estimate-prior.json"))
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
                estimate_prior: None,
            }
        );
    }
}

/// One selected restart's row-only data. Debug deliberately excludes its private path.
#[cfg(any(windows, test))]
pub struct RestartHandoffWrite {
    file: RestartHandoffFile,
    prepared: crate::run::handoff::Prepared,
}

#[cfg(any(windows, test))]
impl std::fmt::Debug for RestartHandoffWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestartHandoffWrite")
            .field("rows", &self.prepared.len())
            .finish()
    }
}

#[cfg(any(windows, test))]
impl RestartHandoffWrite {
    pub(crate) fn new(file: RestartHandoffFile, prepared: crate::run::handoff::Prepared) -> Self {
        Self { file, prepared }
    }

    /// Called once by the active process after its runtime and sender have closed.
    pub fn finish(&self) -> String {
        self.finish_for(crate::restart::next_generation().map(crate::run::handoff::Target::Restart))
    }

    /// Publish after close, immediately before starting the selected new version.
    pub fn finish_update(&self, version: &str) -> String {
        self.finish_for(Some(crate::run::handoff::Target::Update(
            version.to_owned(),
        )))
    }

    fn finish_for(&self, target: Option<crate::run::handoff::Target>) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
            });
        // Windows rename does not replace an existing destination. A failed
        // update may retarget the same snapshot for the old supervisor.
        let saved = self.file.clear().ok().and_then(|()| {
            target.and_then(|target| self.file.save_for(&self.prepared, now, &target).ok())
        });
        match saved {
            Some(count) => format!("起動し直す前の名乗りを書きました（{count} 台）。"),
            None => {
                let _ = self.file.clear();
                "起動し直す前の名乗りを書けませんでした。名乗りを渡さずに起動し直します。".into()
            }
        }
    }
}

#[cfg(any(windows, test))]
pub(crate) struct RestartHandoffFile {
    path: Option<PathBuf>,
}

#[cfg(any(windows, test))]
impl RestartHandoffFile {
    pub(crate) fn new(names_path: Option<&Path>) -> Self {
        Self {
            path: names_path
                .and_then(Path::parent)
                .map(|parent| parent.join("restart-handoff.json")),
        }
    }

    fn temporary(path: &Path) -> PathBuf {
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(".tmp");
        temporary.into()
    }

    fn clear(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut result = Ok(());
        for path in [path.clone(), Self::temporary(path)] {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != io::ErrorKind::NotFound
            {
                result = Err(error);
            }
        }
        result
    }

    pub(crate) fn take(
        &self,
        restarted: bool,
        generation: Option<u64>,
        now_utc_ms: i64,
        names: &TrackerNames,
    ) -> (crate::run::handoff::Candidates, Vec<&'static str>) {
        use crate::run::handoff::Target;
        let target = if restarted {
            Some(Target::Restart(generation.unwrap_or(0)))
        } else if crate::restart::update::is_updated() {
            Some(Target::Update(crate::VERSION.to_owned()))
        } else {
            None
        };
        self.take_for(target.as_ref(), now_utc_ms, names)
    }

    fn take_for(
        &self,
        target: Option<&crate::run::handoff::Target>,
        now_utc_ms: i64,
        names: &TrackerNames,
    ) -> (crate::run::handoff::Candidates, Vec<&'static str>) {
        use crate::run::handoff::{Candidates, Target};
        let mut notices = Vec::new();
        let candidates = if let Some(target) = target {
            match self.path.as_ref().map(|path| {
                use std::io::Read as _;
                let mut bytes = Vec::new();
                File::open(path)?.take(65_537).read_to_end(&mut bytes)?;
                Ok::<_, io::Error>(bytes)
            }) {
                Some(Ok(bytes)) => match match target {
                    Target::Restart(generation) => {
                        Candidates::read(&bytes, now_utc_ms, Some(*generation), names)
                    }
                    Target::Update(_) => Candidates::read_for(&bytes, now_utc_ms, target, names),
                } {
                    Ok(candidates) => candidates,
                    Err(reason) => {
                        notices.push(reason.message());
                        Candidates::default()
                    }
                },
                _ => {
                    notices.push("起動し直す前の名乗りを使いませんでした（ファイルを読めない）。");
                    Candidates::default()
                }
            }
        } else {
            // An ordinary launch must not read a leftover file at all.
            Candidates::default()
        };
        if self.clear().is_err() {
            notices.push("起動し直す前の名乗りのファイルを消せませんでした。起動は続けます。");
        }
        (candidates, notices)
    }

    #[cfg(test)]
    pub(crate) fn save(
        &self,
        prepared: &crate::run::handoff::Prepared,
        now_utc_ms: i64,
        generation: u64,
    ) -> Result<usize, ()> {
        self.save_for(
            prepared,
            now_utc_ms,
            &crate::run::handoff::Target::Restart(generation),
        )
    }

    fn save_for(
        &self,
        prepared: &crate::run::handoff::Prepared,
        now_utc_ms: i64,
        target: &crate::run::handoff::Target,
    ) -> Result<usize, ()> {
        let result = (|| {
            let path = self.path.as_deref().ok_or(())?;
            let parent = path.parent().ok_or(())?;
            fs::create_dir_all(parent).map_err(|_| ())?;
            let bytes = prepared.encode_for(now_utc_ms, target).map_err(|_| ())?;
            let temporary = Self::temporary(path);
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&temporary)
                .map_err(|_| ())?;
            file.write_all(&bytes)
                .and_then(|()| file.sync_all())
                .map_err(|_| ())?;
            drop(file);
            fs::rename(temporary, path).map_err(|_| ())?;
            Ok(prepared.len())
        })();
        if result.is_err() {
            let _ = self.clear();
        }
        result
    }
}

#[cfg(test)]
mod handoff_tests {
    use super::*;
    use crate::run::handoff::Prepared;
    use serde_json::json;

    fn prepared() -> Prepared {
        serde_json::from_value(
            json!({"rows":[{"slot":0,"number":1,"firmware":"1.2.3","host":true,"wifi_connected":false}]}),
        )
        .unwrap()
    }

    #[test]
    fn every_launch_consumes_both_files_even_when_the_handoff_is_rejected() {
        let directory = TestDirectory::new().unwrap();
        let names = directory.0.join("tracker-names.json");
        let file = RestartHandoffFile::new(Some(&names));
        let path = directory.0.join("restart-handoff.json");
        for (restarted, generation) in [
            (false, None),
            (true, None),
            (true, Some(0)),
            (true, Some(2)),
            (true, Some(1)),
        ] {
            file.save(&prepared(), 100_000, 1).unwrap();
            fs::write(
                RestartHandoffFile::temporary(&path),
                b"synthetic incomplete",
            )
            .unwrap();
            let (_, notices) = file.take(restarted, generation, 101_500, &TrackerNames::default());
            assert!(!path.exists());
            assert!(!RestartHandoffFile::temporary(&path).exists());
            if !restarted {
                assert!(notices.is_empty());
            }
        }
    }

    #[test]
    fn failed_write_removes_old_data_and_failed_deletion_is_non_fatal() {
        let directory = TestDirectory::new().unwrap();
        let names = directory.0.join("tracker-names.json");
        let file = RestartHandoffFile::new(Some(&names));
        let path = directory.0.join("restart-handoff.json");
        file.save(&prepared(), 100_000, 1).unwrap();
        fs::create_dir(RestartHandoffFile::temporary(&path)).unwrap();
        assert!(file.save(&prepared(), 101_000, 2).is_err());
        assert!(
            !path.exists(),
            "failed write retained a previous generation"
        );
        let (_, notices) = file.take(true, Some(2), 101_500, &TrackerNames::default());
        assert!(notices.iter().any(|line| line.contains("消せません")));
        for line in notices {
            assert!(!line.contains(&directory.0.display().to_string()));
        }
    }

    #[test]
    fn stale_file_that_cannot_be_replaced_is_never_accepted_for_the_next_generation() {
        let directory = TestDirectory::new().unwrap();
        let names = directory.0.join("tracker-names.json");
        let file = RestartHandoffFile::new(Some(&names));
        file.save(&prepared(), 100_000, 1).unwrap();
        let (_, notices) = file.take(true, Some(2), 101_500, &TrackerNames::default());
        assert_eq!(
            notices,
            vec![crate::run::handoff::Rejected::Generation.message()]
        );
    }

    #[test]
    fn update_target_is_checked_and_every_startup_deletes_both_handoff_files() {
        use crate::run::handoff::Target;
        let directory = TestDirectory::new().unwrap();
        let names_path = directory.0.join("tracker-names.json");
        let file = RestartHandoffFile::new(Some(&names_path));
        let path = directory.0.join("restart-handoff.json");
        let target = Target::Update("0.1.1-beta.2".into());
        for (read_target, rejected) in [
            (Some(target.clone()), false),
            (Some(Target::Update("0.1.1-beta.1".into())), true),
            (Some(Target::Restart(1)), true),
            (None, false),
        ] {
            file.save_for(&prepared(), 100_000, &target).unwrap();
            fs::write(RestartHandoffFile::temporary(&path), b"unfinished").unwrap();
            let (_, notices) =
                file.take_for(read_target.as_ref(), 101_000, &TrackerNames::default());
            assert_eq!(!notices.is_empty(), rejected);
            assert!(!path.exists());
            assert!(!RestartHandoffFile::temporary(&path).exists());
        }
        // A normal launch does not parse even corrupt leftover data.
        fs::write(&path, b"not JSON and not a handoff").unwrap();
        let (_, notices) = file.take_for(None, 101_000, &TrackerNames::default());
        assert!(notices.is_empty());
        assert!(!path.exists());
    }
}
