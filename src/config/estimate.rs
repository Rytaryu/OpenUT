//! Change only the selected estimate mode, retaining the rest of the source text.

use super::{EstimateMode, RunConfig, fs, invalid_config, io};
use std::path::Path;

impl RunConfig {
    pub fn save_estimate_mode(path: &Path, mode: EstimateMode) -> io::Result<()> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error),
        };
        let updated = replace_mode(&text, mode)?;
        crate::paths::replace_file(path, updated.as_bytes())
    }
}

fn replace_mode(text: &str, mode: EstimateMode) -> io::Result<String> {
    let document = toml::de::DeTable::parse(text).map_err(|_| invalid_config())?;
    let (name, value) = match mode {
        EstimateMode::Hold => ("hold", "\"hold\""),
        EstimateMode::Estimate => ("estimate", "\"estimate\""),
    };
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut updated = text.to_owned();
    if let Some(estimate) = document.get_ref().get("estimate") {
        let table = estimate.as_ref().as_table().ok_or_else(invalid_config)?;
        if let Some(mode) = table.get("mode") {
            updated.replace_range(mode.span(), value);
        } else {
            let span = estimate.span();
            let source = text.get(span.clone()).ok_or_else(invalid_config)?;
            if source.starts_with('{') {
                let separator = if table.is_empty() { "" } else { "," };
                updated.insert_str(span.start + 1, &format!(" mode = {value}{separator} "));
            } else if source.starts_with('[') {
                // The parser's span for an explicit table is its header. Insert
                // after that header's line, retaining its trailing comment.
                let at = text[span.end..]
                    .find('\n')
                    .map(|offset| span.end + offset + 1)
                    .unwrap_or(text.len());
                let prefix = if text[..at].ends_with('\n') {
                    ""
                } else {
                    newline
                };
                updated.insert_str(at, &format!("{prefix}mode = {value}{newline}"));
            } else {
                // Dotted keys and child tables leave an implicit parent. A root
                // dotted assignment can extend it without moving any old text.
                updated.insert_str(0, &format!("estimate.mode = {value}{newline}"));
            }
        }
    } else {
        let prefix = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            newline
        };
        updated.push_str(&format!(
            "{prefix}[estimate]{newline}mode = {value}{newline}"
        ));
    }
    // Validate the insertion before touching the original file.
    let checked = toml::de::DeTable::parse(&updated).map_err(|_| invalid_config())?;
    let saved_mode = checked
        .get_ref()
        .get("estimate")
        .and_then(|estimate| estimate.get_ref().get("mode"))
        .and_then(|mode| mode.get_ref().as_str());
    if saved_mode != Some(name) {
        return Err(invalid_config());
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConfigWarning, EstimateReport, EstimateSettings};
    use crate::paths::TestDirectory;

    #[test]
    fn history_defaults_to_true_and_recovers_only_its_invalid_value() {
        assert!(EstimateSettings::default().history);
        for text in ["", "[estimate]", "[estimate]\nmethod='ridge'"] {
            assert!(RunConfig::parse(text).unwrap().estimate.history);
        }
        for enabled in [false, true] {
            let text = format!("[estimate]\nhistory={enabled}\nmethod='ridge'\nreport='tracked'");
            let (config, warning) = RunConfig::parse_with_warning(&text).unwrap();
            assert_eq!(config.estimate.history, enabled);
            assert_eq!(warning, None);
        }
        for invalid in ["'false'", "0", "[]", "{}"] {
            let (config, warning) = RunConfig::parse_with_warning(&format!(
                "[estimate]\nhistory={invalid}\nmethod='ridge'\nreport='rotation_only'"
            ))
            .unwrap();
            assert!(config.estimate.history);
            assert_eq!(config.estimate.method, crate::config::EstimateMethod::Ridge);
            assert_eq!(config.estimate.report, EstimateReport::RotationOnly);
            assert_eq!(warning, Some(ConfigWarning::Estimate));
        }
    }

    #[test]
    fn mode_writes_preserve_every_other_byte_and_its_order() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for original in [
            "[estimate]\nmode='hold'\nmethod='ridge' # experiment\ngate='turn'\nhistory=false\n",
            "estimate = { mode='hold', method='ridge', gate='turn' }\n",
            "# heading\n[record]\nmotion=true\n[estimate]\nreport='tracked'\nmode = 'hold' # keep\nrunaway=true\n[unknown]\nz=3\na=[1,2]\n",
            "[\"estimate\"] # keep\n'モード'='private'\n'mode' = 'hold'\nreport='tracked'\n",
            "estimate.mode='hold'\nestimate.report='tracked'\n[record]\nmotion=true\n",
            "\"estimate\".'mode'='hold'\n'other'='keep'\n",
            "estimate = { report='tracked', mode='hold', runaway=true }\n[record]\nmotion=true\n",
            "[estimate]\nmode='''hold'''\n[record]\nmotion=true\n",
            "[estimate]\nmode={ private='untouched except mode' }\nrunaway=true\n",
            "[estimate]\r\nmode='hold' # retained\r\n[record]\r\nmotion=true\r\n",
            "[estimate]\nmode='hold'\n[other]\ntext='''\n[estimate]\nmode='fake'\n'''\n",
        ] {
            let parsed = toml::de::DeTable::parse(original).unwrap();
            let span = parsed.get_ref()["estimate"]
                .get_ref()
                .get("mode")
                .unwrap()
                .span();
            let mut expected = original.to_owned();
            expected.replace_range(span, "\"estimate\"");
            fs::write(&path, original)?;
            RunConfig::save_estimate_mode(&path, EstimateMode::Estimate)?;
            assert_eq!(fs::read_to_string(&path)?, expected);
            assert_eq!(
                RunConfig::read(Some(&path)).0.estimate.mode,
                EstimateMode::Estimate
            );
            RunConfig::save_estimate_mode(&path, EstimateMode::Hold)?;
            assert_eq!(
                RunConfig::read(Some(&path)).0.estimate.mode,
                EstimateMode::Hold
            );
        }
        Ok(())
    }

    #[test]
    fn missing_mode_is_added_without_reordering_existing_source() -> io::Result<()> {
        for original in [
            "",
            "# only a comment",
            "[record]\nmotion=true\n",
            "[estimate]\nmethod='ridge'\ngate='turn'\n",
            "[estimate]\nreport='tracked'\nrunaway=true\n[record]\nmotion=true\n",
            "['estimate'] # comment without a final newline",
            "[estimate]\r\nreport='tracked'\r\n[record]\r\nmotion=true\r\n",
            "estimate = {}\n[record]\nmotion=true\n",
            "estimate = { report='tracked', runaway=true }\n[record]\nmotion=true\n",
            "estimate.report='tracked'\n[record]\nmotion=true\n",
            "[estimate.extra]\nvalue=3\n[record]\nmotion=true\n",
            "[estimate.extra]\nvalue=3\n[estimate]\nreport='tracked'\n",
        ] {
            let mut expected: toml::Table = original.parse().unwrap();
            let output = replace_mode(original, EstimateMode::Hold)?;
            expected
                .entry("estimate")
                .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                .as_table_mut()
                .unwrap()
                .insert("mode".to_owned(), toml::Value::String("hold".to_owned()));
            assert_eq!(
                output.parse::<toml::Table>().unwrap(),
                expected,
                "{original}"
            );
            // Removing only the inserted text recovers all the original bytes.
            let before = original.as_bytes();
            let after = output.as_bytes();
            let first = before
                .iter()
                .zip(after)
                .position(|(a, b)| a != b)
                .unwrap_or(before.len());
            let added = after.len() - before.len();
            assert_eq!(&after[..first], &before[..first]);
            assert_eq!(&after[first + added..], &before[first..]);
        }
        Ok(())
    }

    #[test]
    fn invalid_or_unwritable_files_are_not_replaced() -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        for original in [
            "not valid [",
            "estimate=3",
            "[[estimate]]\nmode='hold'\n",
            "[estimate.mode]\nprivate=1\n",
            "estimate.mode.private=1\n",
        ] {
            fs::write(&path, original)?;
            assert!(
                RunConfig::save_estimate_mode(&path, EstimateMode::Estimate).is_err(),
                "{original}"
            );
            assert_eq!(fs::read_to_string(&path)?, original);
        }
        let blocked_parent = directory.0.join("blocked");
        fs::write(&blocked_parent, "keep")?;
        let blocked = blocked_parent.join("config.toml");
        assert!(RunConfig::save_estimate_mode(&blocked, EstimateMode::Hold).is_err());
        assert!(!blocked.exists());
        assert_eq!(fs::read_to_string(&blocked_parent)?, "keep");
        assert!(RunConfig::save_estimate_mode(&directory.0, EstimateMode::Hold).is_err());
        Ok(())
    }

    #[test]
    fn application_defaults_enable_estimation_without_changing_legacy_mode_defaults()
    -> io::Result<()> {
        let directory = TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        assert_eq!(
            RunConfig::read(Some(&path)).0.estimate.mode,
            EstimateMode::Estimate
        );
        assert_eq!(EstimateSettings::default().mode, EstimateMode::Estimate);
        assert_eq!(EstimateSettings::default().report, EstimateReport::Tracked);
        assert_eq!(EstimateMode::default(), EstimateMode::Hold);
        assert_eq!(EstimateReport::default(), EstimateReport::RotationOnly);
        for original in [
            "[estimate]\nmode='unknown'\nreport=12\nrunaway='no'",
            "[estimate]\nmode=4",
        ] {
            let (config, warning) = RunConfig::parse_with_warning(original).unwrap();
            assert_eq!(config.estimate, EstimateSettings::default());
            assert_eq!(warning, Some(ConfigWarning::Estimate));
        }
        RunConfig::save_estimate_mode(&path, EstimateMode::Hold)?;
        assert_eq!(
            RunConfig::read(Some(&path)).0.estimate.mode,
            EstimateMode::Hold
        );
        Ok(())
    }
}

#[cfg(test)]
mod variant_tests {
    use super::*;
    use crate::config::{ConfigWarning, EstimateGate, EstimateMethod};

    #[test]
    fn experimental_method_and_gate_parse_independently_with_one_private_warning() {
        for (method, expected_method) in [
            ("joint", EstimateMethod::Joint),
            ("ridge", EstimateMethod::Ridge),
        ] {
            for (gate, expected_gate) in
                [("score", EstimateGate::Score), ("turn", EstimateGate::Turn)]
            {
                let (config, warning) = RunConfig::parse_with_warning(&format!(
                    "[estimate]\nmethod='{method}'\ngate='{gate}'"
                ))
                .unwrap();
                assert_eq!(config.estimate.method, expected_method);
                assert_eq!(config.estimate.gate, expected_gate);
                assert_eq!(warning, None);
            }
        }
        for invalid in ["'private-invalid-value'", "1", "true", "[]", "{}", "1.5"] {
            for name in ["method", "gate"] {
                let valid = if name == "method" {
                    "gate='score'"
                } else {
                    "method='joint'"
                };
                let (config, warning) = RunConfig::parse_with_warning(&format!("[bridge]\nport=12345\n[estimate]\nmode='hold'\nreport='rotation_only'\nrunaway=false\n{valid}\n{name}={invalid}")).unwrap();
                assert_eq!(config.port, 12345);
                assert_eq!(config.estimate.mode, EstimateMode::Hold);
                assert!(!config.estimate.runaway);
                assert_eq!(
                    config.estimate.method,
                    if name == "method" {
                        EstimateMethod::Ridge
                    } else {
                        EstimateMethod::Joint
                    }
                );
                assert_eq!(
                    config.estimate.gate,
                    if name == "gate" {
                        EstimateGate::Turn
                    } else {
                        EstimateGate::Score
                    }
                );
                assert_eq!(warning, Some(ConfigWarning::Estimate));
                assert!(!warning.unwrap().message().contains("private-invalid-value"));
            }
        }
        let (config, warning) =
            RunConfig::parse_with_warning("[estimate]\nmethod='bad'\ngate='bad'").unwrap();
        assert_eq!(config.estimate, crate::config::EstimateSettings::default());
        assert_eq!(warning, Some(ConfigWarning::Estimate));
    }

    #[test]
    fn switching_mode_preserves_method_gate_comments_and_experimental_values() -> io::Result<()> {
        let directory = crate::paths::TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let original =
            "# experiment\n[estimate]\nmethod='ridge' # retained\ngate='turn'\nreport='tracked'\n";
        fs::write(&path, original)?;
        for mode in [
            EstimateMode::Hold,
            EstimateMode::Estimate,
            EstimateMode::Hold,
        ] {
            RunConfig::save_estimate_mode(&path, mode)?;
            let (config, warning) = RunConfig::read(Some(&path));
            assert_eq!(warning, None);
            assert_eq!(config.estimate.mode, mode);
            assert_eq!(config.estimate.method, EstimateMethod::Ridge);
            assert_eq!(config.estimate.gate, EstimateGate::Turn);
            assert!(
                fs::read_to_string(&path)?
                    .contains("method='ridge' # retained\ngate='turn'\nreport='tracked'")
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    use crate::config::{ConfigWarning, EstimateSettings};

    fn angles(settings: EstimateSettings) -> [u16; 3] {
        [
            settings.turn_torso_deg,
            settings.turn_foot_deg,
            settings.turn_undecided_deg,
        ]
    }

    #[test]
    fn part_turn_angles_have_independent_integer_defaults_and_no_file_alias() {
        for text in [
            "",
            "[estimate]",
            "[estimate]\nturn_deg=1",
            "[estimate]\nturn_deg='ignored'",
        ] {
            let (config, warning) = RunConfig::parse_with_warning(text).unwrap();
            assert_eq!(angles(config.estimate), [5, 10, 10]);
            assert_eq!(warning, None);
        }
        for value in [0, 1, 179, 180] {
            let text = format!(
                "[estimate]\nturn_torso_deg={value}\nturn_foot_deg={value}\nturn_undecided_deg={value}"
            );
            let (config, warning) = RunConfig::parse_with_warning(&text).unwrap();
            assert_eq!(angles(config.estimate), [value; 3]);
            assert_eq!(warning, None);
        }
    }

    #[test]
    fn invalid_part_turn_angles_warn_once_and_restore_only_that_field() {
        let names = ["turn_torso_deg", "turn_foot_deg", "turn_undecided_deg"];
        for (invalid_index, name) in names.iter().enumerate() {
            for invalid in [
                "1.5",
                "'private-invalid-angle'",
                "-1",
                "181",
                "true",
                "[]",
                "{}",
            ] {
                let mut text =
                    "[bridge]\nport=12345\n[estimate]\nrunaway=false\nhistory=false\n".to_owned();
                for (index, field) in names.iter().enumerate() {
                    text.push_str(&format!(
                        "{field}={}\n",
                        if index == invalid_index {
                            invalid.to_owned()
                        } else {
                            (20 + index).to_string()
                        }
                    ));
                }
                let (config, warning) = RunConfig::parse_with_warning(&text).unwrap();
                let mut expected = [20, 21, 22];
                expected[invalid_index] = [5, 10, 10][invalid_index];
                assert_eq!(angles(config.estimate), expected, "{name}={invalid}");
                assert_eq!(warning, Some(ConfigWarning::Estimate));
                assert_eq!(config.port, 12345);
                assert!(!config.estimate.runaway);
                assert!(!config.estimate.history);
                assert!(!warning.unwrap().message().contains("private-invalid-angle"));
            }
        }
        let (_, warning) = RunConfig::parse_with_warning(
            "[estimate]\nturn_torso_deg=-1\nturn_foot_deg=181\nturn_undecided_deg=1.5",
        )
        .unwrap();
        assert_eq!(warning, Some(ConfigWarning::Estimate));
    }

    #[test]
    fn changing_only_estimate_mode_preserves_all_part_turn_values() -> io::Result<()> {
        let directory = crate::paths::TestDirectory::new()?;
        let path = directory.0.join("config.toml");
        let original =
            "[estimate]\nturn_torso_deg=0 # retained\nturn_foot_deg=180\nturn_undecided_deg=7\n";
        fs::write(&path, original)?;
        RunConfig::save_estimate_mode(&path, EstimateMode::Hold)?;
        let (config, warning) = RunConfig::read(Some(&path));
        assert_eq!(warning, None);
        assert_eq!(angles(config.estimate), [0, 180, 7]);
        assert!(
            fs::read_to_string(&path)?
                .contains("turn_torso_deg=0 # retained\nturn_foot_deg=180\nturn_undecided_deg=7\n")
        );
        Ok(())
    }
}
