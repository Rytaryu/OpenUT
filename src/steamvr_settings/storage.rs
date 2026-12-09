use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use openut_core::time::{LogTime, UtcOffset};
use serde::Serialize;
use serde_json::{Map, Value, ser::PrettyFormatter};

use crate::driver_reg::{external_drivers, registry_path};
use crate::paths::{StagedFile, replace_file, stage_file};

use super::{
    HubDriverState, Original, RestoreRecord, SETTINGS_FILE, driver_state, is_hub_driver,
    is_openut_driver, restore_enable, set_enable, settings_path,
};

#[cfg(test)]
mod tests;

const RECORD_FILE: &str = "hub-driver.json";
const BACKUP_DIRECTORY: &str = "steamvr-settings-backup";
const BACKUPS_TO_KEEP: usize = 5;
const MANUAL: &str = "SteamVR を終了し、steamvr.vrsettings の写しを取ってから、\
    driver_vive_ultimate_tracker の enable を false にすると切れます。戻すときは元の値に戻してください。";
const DUPLICATE_TRACKERS: &str = "VIVE Hub の SteamVR ドライバーが有効です。SteamVR にトラッカーが二重に出ます。\
    SteamVR を終了してから openut driver hub-off を実行してください。";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HubToggle {
    Off,
    On,
}

impl HubToggle {
    fn command(self) -> &'static str {
        match self {
            Self::Off => "hub-off",
            Self::On => "hub-on",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HubDriverError {
    MissingSettings,
    ReadSettings(io::ErrorKind),
    InvalidSettings,
    SteamVrRunning,
    ProcessUnavailable,
    Lock(io::ErrorKind),
    Backup(io::ErrorKind),
    RestoreRecord(io::ErrorKind),
    RecordDestination,
    UnboundRecord,
    Write(io::ErrorKind),
    Changed,
    Verify,
}

impl fmt::Display for HubDriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSettings => write!(
                f,
                "SteamVR の設定ファイルが見つかりませんでした。\n{MANUAL}"
            ),
            Self::ReadSettings(kind) => {
                write!(f, "SteamVR の設定を読めませんでした（{kind}）。\n{MANUAL}")
            }
            Self::InvalidSettings => {
                write!(f, "SteamVR の設定の形式を確認できませんでした。\n{MANUAL}")
            }
            Self::SteamVrRunning => {
                f.write_str("SteamVR を終了してから、もう一度実行してください。")
            }
            Self::ProcessUnavailable => {
                f.write_str("SteamVR が終了していることを確認できませんでした。")
            }
            Self::Lock(kind) => write!(f, "設定を切り替える準備ができませんでした（{kind}）。"),
            Self::Backup(kind) => {
                write!(f, "SteamVR の設定の写しを保存できませんでした（{kind}）。")
            }
            Self::RestoreRecord(kind) => {
                write!(f, "設定を戻すための記録を処理できませんでした（{kind}）。")
            }
            Self::RecordDestination => f.write_str(
                "現在の SteamVR の設定は復元用の記録と一致しません。復元用の記録を残しました。",
            ),
            Self::UnboundRecord => f.write_str(
                "以前の復元用の記録から SteamVR の設定を特定できません。復元用の記録を残しました。",
            ),
            Self::Write(kind) => write!(f, "SteamVR の設定を保存できませんでした（{kind}）。"),
            Self::Changed => {
                f.write_str("SteamVR の設定が変更されました。もう一度実行してください。")
            }
            Self::Verify => f.write_str("保存した SteamVR の設定を確認できませんでした。"),
        }
    }
}

impl std::error::Error for HubDriverError {}

/// An installation's registry, settings backup, and restore record locations.
pub struct HubDriver {
    registry: PathBuf,
    data: PathBuf,
    own_driver: PathBuf,
}

impl HubDriver {
    pub fn new(local_app_data: &Path, executable: &Path) -> Self {
        Self {
            registry: registry_path(local_app_data),
            data: local_app_data.join("OpenUT"),
            own_driver: executable.with_file_name("openut"),
        }
    }

    /// Read the driver registrations and settings without editing either file.
    pub fn status(&self, process_running: Option<bool>) -> Result<String, HubDriverError> {
        let registry = self.registry()?;
        let path = settings_path(&registry).ok_or(HubDriverError::MissingSettings)?;
        let state = read_settings(&path)?.state;
        let registered = |value| if value { "あり" } else { "なし" };
        let process = match process_running {
            Some(true) => "動作中",
            Some(false) => "停止中",
            None => "確認できません",
        };
        Ok(format!(
            "OpenUT ドライバーの登録　{}\nVIVE Hub ドライバーの登録　{}\n\
             VIVE Hub ドライバーの enable　{}\n元に戻すための記録　{}\nSteamVR　{}",
            registered(
                external_drivers(&registry).any(|path| is_openut_driver(path, &self.own_driver))
            ),
            registered(external_drivers(&registry).any(is_hub_driver)),
            state.enable_text(),
            self.record().status(),
            process,
        ))
    }

    /// Read at startup only. An unavailable settings file cannot prove the warning applies.
    pub fn startup_notice(&self) -> Option<&'static str> {
        (self.state().ok()? == HubDriverState::Enabled).then_some(DUPLICATE_TRACKERS)
    }

    /// Read the state needed by release startup and settings, without writing.
    pub fn state(&self) -> Result<HubDriverState, HubDriverError> {
        let registry = self.registry()?;
        if !external_drivers(&registry).any(is_hub_driver) {
            return Ok(HubDriverState::Absent);
        }
        let path = settings_path(&registry).ok_or(HubDriverError::MissingSettings)?;
        let state = read_settings(&path)?.state;
        Ok(if state == Original::Disabled {
            HubDriverState::Disabled
        } else {
            HubDriverState::Enabled
        })
    }

    /// Apply one explicit user request. No filesystem writes are needed for status or startup.
    pub fn toggle(
        &self,
        action: HubToggle,
        processes: impl FnMut() -> io::Result<bool>,
        log: impl FnOnce(&str),
    ) -> Result<&'static str, HubDriverError> {
        self.toggle_using(action, processes, replace_file, stage_file, log)
    }

    /// Restore only a saved change during uninstall, preserving an unrecorded user choice.
    pub fn restore_recorded(
        &self,
        mut processes: impl FnMut() -> io::Result<bool>,
        log: impl FnOnce(&str),
    ) -> Result<bool, HubDriverError> {
        let mut audit = Audit::default();
        let result = match self.record() {
            Record::Missing => Ok(false),
            Record::Unreadable => Err(HubDriverError::RestoreRecord(io::ErrorKind::InvalidData)),
            Record::Valid(_) => self
                .change(
                    HubToggle::On,
                    true,
                    &mut processes,
                    &mut replace_file,
                    stage_file,
                    &mut audit,
                )
                .map(|_| true),
        };
        log(&format!(
            "VIVE Hubドライバー復元　復元 {}　結果 {}",
            if result == Ok(true) {
                "した"
            } else {
                "していない"
            },
            match &result {
                Ok(_) => "成功".to_owned(),
                Err(error) => format!("失敗（{error}）"),
            },
        ));
        result
    }

    fn toggle_using(
        &self,
        action: HubToggle,
        mut processes: impl FnMut() -> io::Result<bool>,
        mut replace: impl FnMut(&Path, &[u8]) -> io::Result<()>,
        stage: impl FnOnce(&Path, &[u8]) -> io::Result<StagedFile>,
        log: impl FnOnce(&str),
    ) -> Result<&'static str, HubDriverError> {
        let mut audit = Audit::default();
        let result = self.change(
            action,
            false,
            &mut processes,
            &mut replace,
            stage,
            &mut audit,
        );
        let outcome = match &result {
            Ok(message) => (*message).to_owned(),
            Err(error) => error
                .to_string()
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned(),
        };
        log(&format!(
            "{}　{outcome}　enable {} → {}　元に戻すための記録 {}",
            action.command(),
            audit.before.map_or("不明", Original::enable_text),
            audit.after.map_or("不明", Original::enable_text),
            audit.record,
        ));
        result
    }

    fn change(
        &self,
        action: HubToggle,
        recorded_only: bool,
        processes: &mut impl FnMut() -> io::Result<bool>,
        replace: &mut impl FnMut(&Path, &[u8]) -> io::Result<()>,
        stage: impl FnOnce(&Path, &[u8]) -> io::Result<StagedFile>,
        audit: &mut Audit,
    ) -> Result<&'static str, HubDriverError> {
        ensure_stopped(processes)?;
        let path = self.selected_settings()?;
        let _lock = self
            .lock()
            .map_err(|error| HubDriverError::Lock(error.kind()))?;
        ensure_stopped(processes)?;
        if self.selected_settings()? != path {
            return Err(HubDriverError::Changed);
        }
        let record = self.record();
        if recorded_only {
            match &record {
                Record::Missing => return Err(HubDriverError::Changed),
                Record::Unreadable => {
                    return Err(HubDriverError::RestoreRecord(io::ErrorKind::InvalidData));
                }
                Record::Valid(_) => {}
            }
        }
        let recorded_before = record.original_for(&path)?;
        let SettingsSnapshot {
            bytes,
            values: mut settings,
            state,
        } = read_settings(&path)?;
        audit.before = Some(state);
        audit.after = Some(state);
        let record_path = self.data.join(RECORD_FILE);
        let original = settings.clone();

        match action {
            HubToggle::Off => set_enable(&mut settings, false),
            HubToggle::On => restore_enable(&mut settings, state, recorded_before),
        }

        let staged = if settings != original {
            let encoded = encode(&settings)?;
            let staged =
                stage(&path, &encoded).map_err(|error| HubDriverError::Write(error.kind()))?;
            if action == HubToggle::Off {
                self.archive(&bytes, replace)
                    .map_err(|error| HubDriverError::Backup(error.kind()))?;
            }
            Some(staged)
        } else {
            None
        };

        let new_record = if action == HubToggle::Off && recorded_before.is_none() {
            let encoded = encode(&RestoreRecord::new(state, &path))?;
            let unreadable = record == Record::Unreadable;
            audit.record = if unreadable {
                "読めない記録の書き直しに失敗"
            } else {
                "保存に失敗"
            };
            replace(&record_path, &encoded)
                .map_err(|error| HubDriverError::RestoreRecord(error.kind()))?;
            audit.record = if unreadable {
                "読めない記録を書き直しました"
            } else {
                "保存しました"
            };
            Some(encoded)
        } else {
            if action == HubToggle::Off {
                audit.record = "既存の記録を使用";
            }
            None
        };

        let ready = ensure_stopped(processes)
            .and_then(|()| self.ensure_settings_unchanged(&path, &bytes))
            .and_then(|()| {
                if recorded_only && self.record() != record {
                    Err(HubDriverError::Changed)
                } else {
                    Ok(())
                }
            });
        if let Err(error) = ready {
            if let Some(record) = new_record {
                audit.record = cancel_record(&record_path, &record);
            }
            return Err(error);
        }

        let changed = staged.is_some();
        if let Some(staged) = staged {
            audit.after = None;
            if let Err(error) = staged.replace() {
                // Cancel only if the selected destination still has the original contents.
                if self.ensure_settings_unchanged(&path, &bytes).is_ok() {
                    audit.after = Some(state);
                    if let Some(record) = new_record {
                        audit.record = cancel_record(&record_path, &record);
                    }
                }
                return Err(HubDriverError::Write(error.kind()));
            }
            let verified = read_settings(&path).map_err(|_| HubDriverError::Verify)?;
            audit.after = Some(verified.state);
            if verified.values != settings {
                return Err(HubDriverError::Verify);
            }
        }

        if action == HubToggle::On {
            if recorded_only {
                if self.record() != record {
                    return Err(HubDriverError::Changed);
                }
                remove_restore_record(&record_path)?;
                audit.record = "削除しました";
            } else {
                audit.record = match fs::remove_file(&record_path) {
                    Ok(()) if record == Record::Unreadable => "読めない記録を削除しました",
                    Ok(()) => "削除しました",
                    Err(error) if error.kind() == io::ErrorKind::NotFound => "記録なし",
                    Err(_) => "削除できませんでした",
                };
            }
        }
        Ok(match (action, changed) {
            (HubToggle::Off, true) => "VIVE Hub の SteamVR ドライバーを切りました。",
            (HubToggle::Off, false) => "すでに切ってあります。",
            (HubToggle::On, true) => "VIVE Hub の SteamVR ドライバーを有効に戻しました。",
            (HubToggle::On, false) => "すでに有効です。",
        })
    }

    fn selected_settings(&self) -> Result<PathBuf, HubDriverError> {
        let path = settings_path(&self.registry()?).ok_or(HubDriverError::MissingSettings)?;
        fs::canonicalize(path).map_err(read_error)
    }

    fn ensure_settings_unchanged(&self, path: &Path, bytes: &[u8]) -> Result<(), HubDriverError> {
        if self.selected_settings()? == path && fs::read(path).map_err(read_error)? == bytes {
            Ok(())
        } else {
            Err(HubDriverError::Changed)
        }
    }

    fn registry(&self) -> Result<Value, HubDriverError> {
        crate::vrpaths::read(&self.registry).map_err(|error| match error {
            crate::vrpaths::ReadError::Io(kind) => read_error(io::Error::from(kind)),
            _ => HubDriverError::InvalidSettings,
        })
    }

    fn record(&self) -> Record {
        match fs::read(self.data.join(RECORD_FILE)) {
            Ok(bytes) => RestoreRecord::read(&bytes).map_or(Record::Unreadable, Record::Valid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Record::Missing,
            Err(_) => Record::Unreadable,
        }
    }

    fn lock(&self) -> io::Result<File> {
        fs::create_dir_all(&self.data)?;
        // Keep a stable lock separate from the record and settings we replace.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.data.join(".hub-driver.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    fn archive(
        &self,
        bytes: &[u8],
        replace: &mut impl FnMut(&Path, &[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        let millis = i64::try_from(time.as_millis()).map_err(io::Error::other)?;
        self.archive_at(bytes, replace, millis)
    }

    fn archive_at(
        &self,
        bytes: &[u8],
        replace: &mut impl FnMut(&Path, &[u8]) -> io::Result<()>,
        millis: i64,
    ) -> io::Result<()> {
        let folder = self.data.join(BACKUP_DIRECTORY);
        let (date, clock) = LogTime(millis).to_local(UtcOffset(0));
        let timestamp = format!("{date}T{clock}Z").replace(':', "");
        let prefix = format!("{SETTINGS_FILE}.{timestamp}-");
        let mut index = 0;
        match fs::read_dir(&folder) {
            Ok(entries) => {
                for entry in entries {
                    let name = entry?.file_name();
                    if let Some(suffix) = name
                        .to_str()
                        .filter(|name| is_backup_name(name))
                        .and_then(|name| name.strip_prefix(&prefix))
                    {
                        // Retention removes low suffixes; reusing them would sort a new backup last.
                        index = index.max(suffix.parse::<usize>().map_err(io::Error::other)? + 1);
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let path = (index..10_000)
            .map(|index| folder.join(format!("{prefix}{index:04}")))
            .find(|path| !path.exists())
            .ok_or_else(|| io::Error::other("SteamVR backup names exhausted"))?;
        replace(&path, bytes)?;

        let mut backups = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.file_name().to_str().is_some_and(is_backup_name)
            {
                backups.push(entry.path());
            }
        }
        backups.sort_unstable_by(|a, b| b.cmp(a));
        for backup in backups.into_iter().skip(BACKUPS_TO_KEEP) {
            fs::remove_file(backup)?;
        }
        Ok(())
    }
}

fn remove_restore_record(path: &Path) -> Result<(), HubDriverError> {
    fs::remove_file(path).map_err(|error| HubDriverError::RestoreRecord(error.kind()))
}

#[derive(PartialEq, Eq)]
enum Record {
    Missing,
    Unreadable,
    Valid(RestoreRecord),
}

impl Record {
    fn original_for(&self, destination: &Path) -> Result<Option<Original>, HubDriverError> {
        match self {
            Self::Valid(record) => match record.destination.as_deref() {
                Some(path) if path == destination => Ok(Some(record.before)),
                Some(_) => Err(HubDriverError::RecordDestination),
                None => Err(HubDriverError::UnboundRecord),
            },
            Self::Missing | Self::Unreadable => Ok(None),
        }
    }

    fn status(self) -> &'static str {
        match self {
            Self::Missing => "なし",
            Self::Unreadable => "読めません",
            Self::Valid(_) => "あり",
        }
    }
}

fn cancel_record(path: &Path, expected: &[u8]) -> &'static str {
    match fs::read(path) {
        Ok(bytes) if bytes == expected && fs::remove_file(path).is_ok() => {
            "今回の記録を取り消しました"
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => "今回の記録は残っていません",
        _ => "今回の記録を取り消せませんでした",
    }
}

struct Audit {
    before: Option<Original>,
    after: Option<Original>,
    record: &'static str,
}

impl Default for Audit {
    fn default() -> Self {
        Self {
            before: None,
            after: None,
            record: "変更なし",
        }
    }
}

fn ensure_stopped(check: &mut impl FnMut() -> io::Result<bool>) -> Result<(), HubDriverError> {
    match check() {
        Ok(false) => Ok(()),
        Ok(true) => Err(HubDriverError::SteamVrRunning),
        Err(_) => Err(HubDriverError::ProcessUnavailable),
    }
}

fn read_error(error: io::Error) -> HubDriverError {
    match error.kind() {
        io::ErrorKind::NotFound => HubDriverError::MissingSettings,
        kind => HubDriverError::ReadSettings(kind),
    }
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
}

struct SettingsSnapshot {
    bytes: Vec<u8>,
    values: Map<String, Value>,
    state: Original,
}

fn read_settings(path: &Path) -> Result<SettingsSnapshot, HubDriverError> {
    let bytes = fs::read(path).map_err(read_error)?;
    let values =
        serde_json::from_slice(strip_bom(&bytes)).map_err(|_| HubDriverError::InvalidSettings)?;
    let state = driver_state(&values).ok_or(HubDriverError::InvalidSettings)?;
    Ok(SettingsSnapshot {
        bytes,
        values,
        state,
    })
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, HubDriverError> {
    let mut bytes = Vec::new();
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut bytes,
            PrettyFormatter::with_indent(b"   "),
        ))
        .map_err(|_| HubDriverError::InvalidSettings)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn is_backup_name(name: &str) -> bool {
    let Some(name) = name
        .strip_prefix(SETTINGS_FILE)
        .and_then(|n| n.strip_prefix('.'))
    else {
        return false;
    };
    let bytes = name.as_bytes();
    bytes.len() == 27
        && bytes.iter().copied().enumerate().all(|(i, byte)| match i {
            4 | 7 | 22 => byte == b'-',
            10 => byte == b'T',
            17 => byte == b'.',
            21 => byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
}
