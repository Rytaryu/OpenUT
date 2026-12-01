use serde_json::json;

use crate::paths::TestDirectory;

use super::*;

#[test]
fn failed_record_and_settings_writes_keep_the_original_settings() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    fs::create_dir_all(driver.registry.parent().unwrap())?;
    fs::write(&driver.registry, json!({"config": [&root.0]}).to_string())?;
    let settings = root.0.join(SETTINGS_FILE);
    let before = b"{\n   \"unrelated\": true\n}\n";
    fs::write(&settings, before)?;

    let record = driver.data.join(RECORD_FILE);
    for (failed_path, failure) in [
        (
            &record,
            HubDriverError::RestoreRecord(io::ErrorKind::WriteZero),
        ),
        (&settings, HubDriverError::Write(io::ErrorKind::WriteZero)),
    ] {
        let result = driver.toggle_using(
            HubToggle::Off,
            || Ok(false),
            |path, bytes| {
                if path == failed_path {
                    // Simulate a partial temporary-write failure before the replacement.
                    let temporary = path.with_extension("fixture-partial");
                    fs::write(&temporary, &bytes[..1])?;
                    fs::remove_file(temporary)?;
                    return Err(io::Error::from(io::ErrorKind::WriteZero));
                }
                replace_file(path, bytes)
            },
            |_| {},
        );
        assert_eq!(result, Err(failure));
        assert_eq!(fs::read(&settings)?, before);
        assert_eq!(record.is_file(), failed_path == &settings);
    }
    assert_eq!(driver.record().original(), Some(Original::NoSection));
    driver.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
    driver.toggle(HubToggle::On, || Ok(false), |_| {}).unwrap();
    assert_eq!(
        read_settings(&settings).unwrap().values,
        json!({"unrelated": true}).as_object().unwrap().clone()
    );
    Ok(())
}

#[test]
fn rechecks_steamvr_after_saving_recovery_files() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    fs::create_dir_all(driver.registry.parent().unwrap())?;
    fs::write(&driver.registry, json!({"config": [&root.0]}).to_string())?;
    let settings = root.0.join(SETTINGS_FILE);
    fs::write(&settings, b"{}\n")?;

    let mut checks = 0;
    let result = driver.toggle(
        HubToggle::Off,
        || {
            checks += 1;
            Ok(checks == 3)
        },
        |_| {},
    );
    assert_eq!(result, Err(HubDriverError::SteamVrRunning));
    assert_eq!(fs::read(settings)?, b"{}\n");
    Ok(())
}
