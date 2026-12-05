//! Independent release preferences with preserving, atomic writes.

use std::fs;
use std::io;
use std::path::Path;

use toml::{Table, Value};

/// Preferences shared by both desktop launch modes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReleaseSettings {
    pub ask_hub_off: bool,
    pub update_check: bool,
    pub record_next_start: bool,
    pub unconfirmed_commands: bool,
}

impl Default for ReleaseSettings {
    fn default() -> Self {
        Self {
            ask_hub_off: true,
            update_check: true,
            record_next_start: false,
            unconfirmed_commands: false,
        }
    }
}

impl ReleaseSettings {
    /// Missing and mistyped values fall back independently, without enabling recording or commands.
    pub fn parse(text: &str) -> Self {
        let Ok(table) = toml::from_str::<Table>(text) else {
            return Self::default();
        };
        let flag = |section: &str, key: &str, fallback| {
            table
                .get(section)
                .and_then(Value::as_table)
                .and_then(|values| values.get(key))
                .and_then(Value::as_bool)
                .unwrap_or(fallback)
        };
        let defaults = Self::default();
        Self {
            ask_hub_off: flag("steamvr", "ask_hub_off", defaults.ask_hub_off),
            update_check: flag("update", "check", defaults.update_check),
            record_next_start: flag("record", "next_start", defaults.record_next_start),
            unconfirmed_commands: flag(
                "develop",
                "unconfirmed_commands",
                defaults.unconfirmed_commands,
            ),
        }
    }

    pub fn read(path: Option<&Path>) -> Self {
        path.and_then(|path| fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    pub fn set_ask_hub_off(path: &Path, value: bool) -> io::Result<()> {
        set_flag(path, "steamvr", "ask_hub_off", value)
    }

    pub fn set_update_check(path: &Path, value: bool) -> io::Result<()> {
        set_flag(path, "update", "check", value)
    }

    pub fn set_record_next_start(path: &Path, value: bool) -> io::Result<()> {
        set_flag(path, "record", "next_start", value)
    }

    pub fn set_unconfirmed_commands(path: &Path, value: bool) -> io::Result<()> {
        set_flag(path, "develop", "unconfirmed_commands", value)
    }

    /// Consume the one-shot request only after the false value was written successfully.
    pub fn take_record_next_start(path: Option<&Path>) -> io::Result<bool> {
        if !Self::read(path).record_next_start {
            return Ok(false);
        }
        let path = path.ok_or(io::ErrorKind::NotFound)?;
        Self::set_record_next_start(path, false)?;
        Ok(true)
    }
}

fn set_flag(path: &Path, section: &str, key: &str, enabled: bool) -> io::Result<()> {
    let mut table = match fs::read_to_string(path) {
        Ok(text) => toml::from_str::<Table>(&text).map_err(|_| super::invalid_config())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Table::new(),
        Err(error) => return Err(error),
    };
    let section = table
        .entry(section.to_owned())
        .or_insert_with(|| Value::Table(Table::new()))
        .as_table_mut()
        .ok_or_else(super::invalid_config)?;
    section.insert(key.to_owned(), Value::Boolean(enabled));
    let text = toml::to_string_pretty(&table).map_err(|_| super::invalid_config())?;
    crate::paths::replace_file(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TestDirectory;

    #[test]
    fn defaults_and_mistyped_preferences_do_not_enable_recording_or_commands() {
        assert_eq!(ReleaseSettings::parse(""), ReleaseSettings::default());
        assert_eq!(ReleaseSettings::parse("["), ReleaseSettings::default());
        for mistyped in ["1", "'true'", "[]", "{}"] {
            let settings = ReleaseSettings::parse(&format!(
                "[steamvr]\nask_hub_off = {mistyped}\n[update]\ncheck = false\n[record]\nnext_start = {mistyped}\n[develop]\nunconfirmed_commands = {mistyped}\n"
            ));
            assert!(settings.ask_hub_off);
            assert!(!settings.update_check);
            assert!(!settings.record_next_start);
            assert!(!settings.unconfirmed_commands);
        }
    }

    #[test]
    fn every_preference_write_preserves_all_other_and_unknown_values() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let original = "log_dir = 'fake logs'\n[steamvr]\nshow_s = 12\n[update]\nfuture = 'keep'\n[record]\nother = 3\n[develop]\nother = false\n[unknown]\nkeep = [1, 2]\n";
        fs::write(&path, original)?;
        ReleaseSettings::set_update_check(&path, false)?;
        ReleaseSettings::set_record_next_start(&path, true)?;
        ReleaseSettings::set_unconfirmed_commands(&path, true)?;
        ReleaseSettings::set_ask_hub_off(&path, false)?;
        let settings = ReleaseSettings::read(Some(&path));
        assert_eq!(
            settings,
            ReleaseSettings {
                ask_hub_off: false,
                update_check: false,
                record_next_start: true,
                unconfirmed_commands: true
            }
        );
        let table: Table = toml::from_str(&fs::read_to_string(&path)?).unwrap();
        assert_eq!(table["log_dir"].as_str(), Some("fake logs"));
        assert_eq!(table["steamvr"]["show_s"].as_integer(), Some(12));
        assert_eq!(table["update"]["future"].as_str(), Some("keep"));
        assert_eq!(table["record"]["other"].as_integer(), Some(3));
        assert_eq!(table["develop"]["other"].as_bool(), Some(false));
        assert_eq!(table["unknown"]["keep"].as_array().unwrap().len(), 2);
        Ok(())
    }

    #[test]
    fn recording_request_is_consumed_before_use_and_failure_keeps_it_disabled() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        ReleaseSettings::set_record_next_start(&path, true)?;
        assert!(ReleaseSettings::take_record_next_start(Some(&path))?);
        assert!(!ReleaseSettings::take_record_next_start(Some(&path))?);
        assert!(!ReleaseSettings::read(Some(&path)).record_next_start);
        fs::write(&path, "record = false\n")?;
        let before = fs::read(&path)?;
        assert!(ReleaseSettings::set_record_next_start(&path, true).is_err());
        assert_eq!(fs::read(&path)?, before);
        assert!(!ReleaseSettings::take_record_next_start(Some(&path))?);
        assert!(!ReleaseSettings::take_record_next_start(None)?);
        Ok(())
    }

    #[test]
    fn unreadable_file_is_not_replaced_by_a_toggle() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        fs::write(&path, "not valid [")?;
        let before = fs::read(&path)?;
        assert_eq!(
            ReleaseSettings::read(Some(&path)),
            ReleaseSettings::default()
        );
        assert!(ReleaseSettings::set_update_check(&path, false).is_err());
        assert_eq!(fs::read(&path)?, before);
        Ok(())
    }
}
