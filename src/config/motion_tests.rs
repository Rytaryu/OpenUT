use super::*;
use crate::paths::TestDirectory;

#[test]
fn motion_recording_requires_an_explicit_boolean_and_keeps_legacy_settings_inert() -> io::Result<()>
{
    let directory = TestDirectory::new()?;
    let path = directory.0.join("config.toml");
    assert_eq!(RunConfig::read(None), (RunConfig::default(), None));
    assert_eq!(RunConfig::read(Some(&path)), (RunConfig::default(), None));
    for text in ["", "[record]\n", "[record]\nnext_start = true\n"] {
        assert_eq!(
            RunConfig::parse_with_warning(text),
            Ok((RunConfig::default(), None))
        );
    }
    for enabled in [false, true] {
        let text =
            format!("[bridge]\nport = 32167\n[record]\nmotion = {enabled}\nnext_start = true\n");
        fs::write(&path, &text)?;
        let (settings, warning) = RunConfig::read(Some(&path));
        assert_eq!(settings.record_motion, enabled);
        assert_eq!(settings.port, 32167);
        assert_eq!(warning, None);
        assert_eq!(fs::read_to_string(&path)?, text);
    }
    Ok(())
}

#[test]
fn invalid_motion_values_disable_only_motion_with_one_fixed_warning() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join("config.toml");
    for value in [
        "'synthetic-private-motion-value'",
        "1",
        "1.5",
        "[]",
        "{}",
        "{ private = 'hidden' }",
    ] {
        let text = format!("[bridge]\nport = 32167\n[record]\nmotion = {value}\n");
        fs::write(&path, &text)?;
        let expected = RunConfig {
            port: 32167,
            ..RunConfig::default()
        };
        assert_eq!(
            RunConfig::parse_with_warning(&text),
            Ok((expected, Some(ConfigWarning::RecordMotion)))
        );
        assert_eq!(
            RunConfig::read(Some(&path)),
            (expected, Some(ConfigWarning::RecordMotion))
        );
        assert_eq!(fs::read_to_string(&path)?, text);
    }
    assert!(
        !ConfigWarning::RecordMotion
            .message()
            .contains("synthetic-private-motion-value")
    );
    assert!(!RunConfig::read(None).0.record_motion);
    Ok(())
}

#[test]
fn changing_release_preferences_preserves_motion_opt_in() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join("config.toml");
    fs::write(&path, "[record]\nmotion = true\nnext_start = true\n")?;
    ReleaseSettings::set_update_check(&path, false)?;
    ReleaseSettings::set_ask_hub_off(&path, false)?;
    assert!(RunConfig::read(Some(&path)).0.record_motion);
    let table = fs::read_to_string(&path)?.parse::<Table>().unwrap();
    assert_eq!(table["record"]["next_start"].as_bool(), Some(true));
    Ok(())
}

#[test]
fn estimate_settings_default_and_invalid_values_are_private_and_independent() {
    for text in ["", "[estimate]\n"] {
        let (config, warning) = RunConfig::parse_with_warning(text).unwrap();
        assert_eq!(config.estimate, EstimateSettings::default());
        assert_eq!(warning, None);
    }
    assert_eq!(RunConfig::default().estimate.mode, EstimateMode::Estimate);
    let (held, warning) = RunConfig::parse_with_warning("[estimate]\nmode='hold'").unwrap();
    assert_eq!(held.estimate.mode, EstimateMode::Hold);
    assert_eq!(warning, None);
    let (config, warning) = RunConfig::parse_with_warning(
        "[estimate]\nmode='estimate'\nreport='tracked'\nrunaway=false",
    )
    .unwrap();
    assert_eq!(
        config.estimate,
        EstimateSettings {
            mode: EstimateMode::Estimate,
            report: EstimateReport::Tracked,
            runaway: false,
            ..EstimateSettings::default()
        }
    );
    assert_eq!(warning, None);
    for text in [
        "mode=42",
        "mode='private-invalid-input'",
        "report=[]",
        "runaway='yes'",
    ] {
        let (config, warning) =
            RunConfig::parse_with_warning(&format!("[bridge]\nport=12345\n[estimate]\n{text}"))
                .unwrap();
        assert_eq!(config.port, 12345);
        assert_eq!(config.estimate, EstimateSettings::default());
        assert_eq!(warning, Some(ConfigWarning::Estimate));
        assert!(
            !ConfigWarning::Estimate
                .message()
                .contains("private-invalid-input")
        );
    }
    let (config, warning) =
        RunConfig::parse_with_warning("[estimate]\nmode='estimate'\nreport=42\nrunaway=false")
            .unwrap();
    assert_eq!(config.estimate.mode, EstimateMode::Estimate);
    assert_eq!(config.estimate.report, EstimateReport::Tracked);
    assert!(!config.estimate.runaway);
    assert_eq!(warning, Some(ConfigWarning::Estimate));
}

#[test]
fn runtime_method_and_gate_defaults_are_independent_of_historical_header_defaults() -> io::Result<()>
{
    let directory = TestDirectory::new()?;
    let path = directory.0.join("config.toml");
    for config in [RunConfig::read(None).0, RunConfig::read(Some(&path)).0] {
        assert_eq!(config.estimate.method, EstimateMethod::Ridge);
        assert_eq!(config.estimate.gate, EstimateGate::Turn);
        assert!(config.estimate.history);
    }
    for (source, method, gate) in [
        ("", EstimateMethod::Ridge, EstimateGate::Turn),
        ("[estimate]", EstimateMethod::Ridge, EstimateGate::Turn),
        (
            "[estimate]\nmethod='joint'",
            EstimateMethod::Joint,
            EstimateGate::Turn,
        ),
        (
            "[estimate]\ngate='score'",
            EstimateMethod::Ridge,
            EstimateGate::Score,
        ),
        (
            "[estimate]\nmethod='joint'\ngate='score'",
            EstimateMethod::Joint,
            EstimateGate::Score,
        ),
    ] {
        fs::write(&path, source)?;
        let (config, warning) = RunConfig::read(Some(&path));
        assert_eq!(config.estimate.method, method);
        assert_eq!(config.estimate.gate, gate);
        assert!(config.estimate.history);
        assert_eq!(warning, None);
        assert_eq!(fs::read_to_string(&path)?, source);
    }
    assert_eq!(EstimateMethod::default(), EstimateMethod::Joint);
    assert_eq!(EstimateGate::default(), EstimateGate::Score);
    Ok(())
}

#[test]
fn missing_report_uses_the_application_default_without_changing_other_settings() -> io::Result<()> {
    let directory = TestDirectory::new()?;
    let path = directory.0.join("config.toml");
    for config in [RunConfig::read(None).0, RunConfig::read(Some(&path)).0] {
        assert_eq!(config.estimate.report, EstimateReport::Tracked);
        assert_eq!(config.estimate.mode, EstimateMode::Estimate);
        assert!(config.estimate.runaway);
    }
    for (text, runaway) in [
        ("", true),
        ("[bridge]\nport=12345", true),
        ("[estimate]\n", true),
        ("[estimate]\nmode='estimate'\nrunaway=false", false),
    ] {
        fs::write(&path, text)?;
        let (config, warning) = RunConfig::read(Some(&path));
        assert_eq!(config.estimate.report, EstimateReport::Tracked);
        assert_eq!(config.estimate.mode, EstimateMode::Estimate);
        assert_eq!(config.estimate.runaway, runaway);
        assert_eq!(warning, None);
        assert_eq!(fs::read_to_string(&path)?, text);
    }
    for (report, expected) in [
        ("", EstimateReport::Tracked),
        ("report='rotation_only'", EstimateReport::RotationOnly),
        ("report='tracked'", EstimateReport::Tracked),
    ] {
        let text = format!("[estimate]\nmode='hold'\nrunaway=false\n{report}");
        let (config, warning) = RunConfig::parse_with_warning(&text).unwrap();
        assert_eq!(config.estimate.report, expected);
        assert_eq!(config.estimate.mode, EstimateMode::Hold);
        assert!(!config.estimate.runaway);
        assert_eq!(warning, None);
    }
    Ok(())
}

#[test]
fn runaway_is_on_unless_the_file_turns_only_it_off() {
    for text in [
        "",
        "[estimate]",
        "[estimate]\nmode='estimate'",
        "[estimate]\nmethod='joint'\ngate='score'",
        "[estimate]\nmode='hold'",
    ] {
        let (config, warning) = RunConfig::parse_with_warning(text).unwrap();
        assert!(config.estimate.runaway, "{text}");
        assert_eq!(warning, None);
    }
    let (config, warning) = RunConfig::parse_with_warning("[estimate]\nrunaway=false").unwrap();
    assert_eq!(
        config.estimate,
        EstimateSettings {
            runaway: false,
            ..EstimateSettings::default()
        }
    );
    assert_eq!(warning, None);
    // A value that is not a boolean is the default, as for the other settings.
    for value in ["'false'", "0", "[]", "{}"] {
        let (config, warning) = RunConfig::parse_with_warning(&format!(
            "[estimate]\nrunaway={value}\nreport='rotation_only'"
        ))
        .unwrap();
        assert!(config.estimate.runaway, "{value}");
        assert_eq!(config.estimate.report, EstimateReport::RotationOnly);
        assert_eq!(warning, Some(ConfigWarning::Estimate));
    }
}

#[test]
fn invalid_report_falls_back_to_tracked_with_one_private_warning() {
    for value in [
        "'private-invalid-report'",
        "42",
        "true",
        "[]",
        "{ private = 'hidden' }",
    ] {
        let text =
            format!("[bridge]\nport=12345\n[estimate]\nmode='hold'\nrunaway=false\nreport={value}");
        let (config, warning) = RunConfig::parse_with_warning(&text).unwrap();
        assert_eq!(config.port, 12345);
        assert_eq!(config.estimate.mode, EstimateMode::Hold);
        assert_eq!(config.estimate.report, EstimateReport::Tracked);
        assert!(!config.estimate.runaway);
        assert_eq!(warning, Some(ConfigWarning::Estimate));
        assert!(
            !warning
                .unwrap()
                .message()
                .contains("private-invalid-report")
        );
        assert!(!warning.unwrap().message().contains("hidden"));
    }
}
