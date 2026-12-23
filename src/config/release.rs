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
    pub update_beta: bool,
}

impl Default for ReleaseSettings {
    fn default() -> Self {
        Self {
            ask_hub_off: true,
            update_check: true,
            update_beta: false,
        }
    }
}

impl ReleaseSettings {
    /// Missing and mistyped preferences fall back independently.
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
            update_beta: flag("update", "beta", defaults.update_beta),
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

    pub fn set_update_beta(path: &Path, value: bool) -> io::Result<()> {
        set_flag(path, "update", "beta", value)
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
    fn missing_and_mistyped_preferences_fall_back_independently() {
        assert_eq!(ReleaseSettings::parse(""), ReleaseSettings::default());
        assert_eq!(ReleaseSettings::parse("["), ReleaseSettings::default());
        for mistyped in ["1", "'true'", "[]", "{}"] {
            let settings = ReleaseSettings::parse(&format!(
                "[steamvr]\nask_hub_off = {mistyped}\n[update]\ncheck = false\nbeta = {mistyped}\n[record]\nnext_start = {mistyped}\n[develop]\nunconfirmed_commands = {mistyped}\n"
            ));
            assert!(settings.ask_hub_off);
            assert!(!settings.update_check);
            assert!(!settings.update_beta);
        }
    }

    #[test]
    fn beta_can_be_retained_while_checks_are_disabled_and_survives_other_writes() -> io::Result<()>
    {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        ReleaseSettings::set_update_beta(&path, true)?;
        ReleaseSettings::set_update_check(&path, false)?;
        ReleaseSettings::set_ask_hub_off(&path, false)?;
        let saved = ReleaseSettings::read(Some(&path));
        assert!(!saved.update_check);
        assert!(saved.update_beta);
        ReleaseSettings::set_update_check(&path, true)?;
        assert!(ReleaseSettings::read(Some(&path)).update_beta);
        for value in ["false", "true"] {
            let settings =
                ReleaseSettings::parse(&format!("[update]\ncheck = 'wrong'\nbeta = {value}\n"));
            assert!(settings.update_check);
            assert_eq!(settings.update_beta, value == "true");
        }
        Ok(())
    }

    #[test]
    fn every_preference_write_preserves_all_other_and_unknown_values() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let original = "log_dir = 'fake logs'\n[steamvr]\nshow_s = 12\n[update]\nfuture = 'keep'\n[record]\nnext_start = true\nother = 3\n[develop]\nunconfirmed_commands = false\nother = false\n[unknown]\nkeep = [1, 2]\n";
        fs::write(&path, original)?;
        ReleaseSettings::set_update_check(&path, false)?;
        ReleaseSettings::set_update_beta(&path, true)?;
        ReleaseSettings::set_ask_hub_off(&path, false)?;
        let settings = ReleaseSettings::read(Some(&path));
        assert_eq!(
            settings,
            ReleaseSettings {
                ask_hub_off: false,
                update_check: false,
                update_beta: true,
            }
        );
        let table: Table = toml::from_str(&fs::read_to_string(&path)?).unwrap();
        assert_eq!(table["log_dir"].as_str(), Some("fake logs"));
        assert_eq!(table["steamvr"]["show_s"].as_integer(), Some(12));
        assert_eq!(table["update"]["future"].as_str(), Some("keep"));
        assert_eq!(table["record"]["other"].as_integer(), Some(3));
        assert_eq!(table["record"]["next_start"].as_bool(), Some(true));
        assert_eq!(table["develop"]["other"].as_bool(), Some(false));
        assert_eq!(
            table["develop"]["unconfirmed_commands"].as_bool(),
            Some(false)
        );
        assert_eq!(table["unknown"]["keep"].as_array().unwrap().len(), 2);
        Ok(())
    }

    #[test]
    fn obsolete_command_switch_is_ignored_even_when_its_type_is_unexpected() {
        for value in ["false", "true", "1", "'true'", "[]", "{}"] {
            assert_eq!(
                ReleaseSettings::parse(&format!("[develop]\nunconfirmed_commands = {value}\n")),
                ReleaseSettings::default()
            );
        }
    }

    #[test]
    fn obsolete_recording_preferences_are_ignored_without_rewriting_the_file() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for value in ["false", "true", "1", "'true'", "[]", "{}"] {
            let text = format!("# preserved\n[record]\nnext_start = {value}\n");
            fs::write(&path, &text)?;
            assert_eq!(
                ReleaseSettings::read(Some(&path)),
                ReleaseSettings::default()
            );
            assert_eq!(fs::read_to_string(&path)?, text);
        }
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
        assert!(ReleaseSettings::set_update_beta(&path, true).is_err());
        assert_eq!(fs::read(&path)?, before);
        Ok(())
    }
}
