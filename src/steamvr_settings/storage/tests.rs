use serde_json::json;

use crate::paths::TestDirectory;

use super::*;

#[test]
fn replays_backup_times_without_reusing_removed_suffixes() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    let folder = driver.data.join(BACKUP_DIRECTORY);
    let mut saved = Vec::new();
    let mut previous_time = None;
    let mut lines =
        include_str!("../../../tests/fixtures/steamvr-settings/backup-times.csv").lines();
    assert_eq!(lines.next(), Some("time_ms,value"));
    for line in lines {
        let (millis, value) = line.split_once(',').unwrap();
        let millis = millis.parse::<i64>().unwrap();
        let value = value.parse::<usize>().unwrap();
        if let Some(previous) = previous_time {
            assert!(millis >= previous, "replay stays in timestamp order");
        }
        previous_time = Some(millis);
        driver.archive_at(
            value.to_string().as_bytes(),
            &mut |path, bytes| {
                assert!(!path.exists(), "never overwrite an existing backup");
                assert!(
                    !saved.contains(&path.to_path_buf()),
                    "never reuse a deleted name"
                );
                saved.push(path.to_path_buf());
                replace_file(path, bytes)
            },
            millis,
        )?;
        let mut backups = fs::read_dir(&folder)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        backups.sort_unstable();
        let values = backups
            .iter()
            .map(|path| Ok(fs::read_to_string(path)?.parse::<usize>().unwrap()))
            .collect::<io::Result<Vec<_>>>()?;
        assert_eq!(
            values,
            (value.saturating_sub(4)..=value).collect::<Vec<_>>()
        );
        assert!(
            backups
                .iter()
                .all(|path| is_backup_name(path.file_name().unwrap().to_str().unwrap()))
        );
    }
    Ok(())
}

#[test]
fn backup_sequence_uses_only_its_timestamp_and_preserves_existing_files() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    let folder = driver.data.join(BACKUP_DIRECTORY);
    fs::create_dir_all(&folder)?;
    let existing = [
        ("1970-01-01T000000.999Z-9999", "older timestamp"),
        ("1970-01-01T000001.000Z-0003", "earlier suffix"),
        ("1970-01-01T000001.000Z-0008", "latest suffix"),
        ("1970-01-01T000001.000Z-9999.keep", "unrelated extension"),
        ("1970-01-01T000001.000Z-10000", "unrelated digit count"),
        ("keep", "unrelated file"),
    ];
    for (name, bytes) in existing {
        fs::write(folder.join(format!("{SETTINGS_FILE}.{name}")), bytes)?;
    }
    driver.archive_at(b"same timestamp", &mut replace_file, 1000)?;
    driver.archive_at(b"next timestamp", &mut replace_file, 1001)?;
    assert_eq!(
        fs::read(folder.join(format!("{SETTINGS_FILE}.1970-01-01T000001.000Z-0009")))?,
        b"same timestamp"
    );
    assert_eq!(
        fs::read(folder.join(format!("{SETTINGS_FILE}.1970-01-01T000001.001Z-0000")))?,
        b"next timestamp"
    );
    for (name, bytes) in existing {
        assert_eq!(
            fs::read_to_string(folder.join(format!("{SETTINGS_FILE}.{name}")))?,
            bytes
        );
    }
    Ok(())
}

#[test]
fn exhausted_backup_suffixes_do_not_wrap_or_overwrite_existing_files() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    let folder = driver.data.join(BACKUP_DIRECTORY);
    fs::create_dir_all(&folder)?;
    let existing = folder.join(format!("{SETTINGS_FILE}.1970-01-01T000001.000Z-9999"));
    fs::write(&existing, b"existing")?;
    let error = driver
        .archive_at(b"new", &mut |_, _| panic!("must not write"), 1000)
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(error.to_string(), "SteamVR backup names exhausted");
    assert_eq!(fs::read(existing)?, b"existing");
    assert_eq!(fs::read_dir(folder)?.count(), 1);
    Ok(())
}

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
    let destination = settings.canonicalize()?;
    for (failed_path, failure) in [
        (
            &record,
            HubDriverError::RestoreRecord(io::ErrorKind::WriteZero),
        ),
        (
            &destination,
            HubDriverError::Write(io::ErrorKind::WriteZero),
        ),
    ] {
        let result = driver.toggle_using(
            HubToggle::Off,
            || Ok(false),
            |path, bytes| inject_staging_failure(path, failed_path, bytes, replace_file),
            |path, bytes| inject_staging_failure(path, failed_path, bytes, stage_file),
            |_| {},
        );
        assert_eq!(result, Err(failure));
        assert_eq!(fs::read(&settings)?, before);
        assert!(!record.exists());
    }
    driver.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
    driver.toggle(HubToggle::On, || Ok(false), |_| {}).unwrap();
    assert_eq!(
        read_settings(&settings).unwrap().values,
        json!({"unrelated": true}).as_object().unwrap().clone()
    );
    Ok(())
}

fn inject_staging_failure<T>(
    path: &Path,
    failed_path: &Path,
    bytes: &[u8],
    stage: impl FnOnce(&Path, &[u8]) -> io::Result<T>,
) -> io::Result<T> {
    if path == failed_path {
        let temporary = path.with_extension("fixture-partial");
        fs::write(&temporary, &bytes[..1])?;
        fs::remove_file(temporary)?;
        Err(io::Error::from(io::ErrorKind::WriteZero))
    } else {
        stage(path, bytes)
    }
}

#[test]
fn rechecks_steamvr_after_saving_recovery_files() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    fs::create_dir_all(driver.registry.parent().unwrap())?;
    fs::write(&driver.registry, json!({"config": [&root.0]}).to_string())?;
    let settings = root.0.join(SETTINGS_FILE);
    fs::write(&settings, b"{}\n")?;
    let record = driver.data.join(RECORD_FILE);

    let mut checks = 0;
    let result = driver.toggle(
        HubToggle::Off,
        || {
            checks += 1;
            if checks != 3 {
                return Ok(false);
            }
            assert!(record.is_file());
            assert!(fs::read_dir(&root.0)?.any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("steamvr.vrsettings.tmp-")
            }));
            Ok(true)
        },
        |_| {},
    );
    assert_eq!(result, Err(HubDriverError::SteamVrRunning));
    assert_eq!(fs::read(&settings)?, b"{}\n");
    assert!(!record.exists());
    assert!(fs::read_dir(&root.0)?.all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("steamvr.vrsettings.tmp-")
    }));

    let enabled = json!({"driver_vive_ultimate_tracker": {"enable": true}});
    fs::write(&settings, enabled.to_string())?;
    driver.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
    driver.toggle(HubToggle::On, || Ok(false), |_| {}).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&settings)?)?,
        enabled
    );
    Ok(())
}

#[test]
fn aborting_a_later_disable_preserves_an_existing_record() -> io::Result<()> {
    let root = TestDirectory::new()?;
    let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
    fs::create_dir_all(driver.registry.parent().unwrap())?;
    fs::write(&driver.registry, json!({"config": [&root.0]}).to_string())?;
    let settings = root.0.join(SETTINGS_FILE);
    fs::write(&settings, b"{}\n")?;
    driver.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
    let record = driver.data.join(RECORD_FILE);
    let saved = fs::read(&record)?;

    let enabled = json!({"driver_vive_ultimate_tracker": {"enable": true}}).to_string();
    fs::write(&settings, &enabled)?;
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
    assert_eq!(fs::read_to_string(settings)?, enabled);
    assert_eq!(fs::read(record)?, saved);
    Ok(())
}

#[test]
fn failed_replacement_cancels_only_a_new_unused_record() -> io::Result<()> {
    for has_prior_record in [false, true] {
        let root = TestDirectory::new()?;
        let driver = HubDriver::new(&root.0, &root.0.join("openut.exe"));
        fs::create_dir_all(driver.registry.parent().unwrap())?;
        fs::write(&driver.registry, json!({"config": [&root.0]}).to_string())?;
        let settings = root.0.join(SETTINGS_FILE);
        let record = driver.data.join(RECORD_FILE);
        fs::write(&settings, b"{}\n")?;
        let prior_record = if has_prior_record {
            driver.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
            fs::write(&settings, b"{}\n")?;
            Some(fs::read(&record)?)
        } else {
            None
        };

        let mut checks = 0;
        let result = driver.toggle(
            HubToggle::Off,
            || {
                checks += 1;
                if checks == 3 {
                    assert!(record.is_file());
                    let staged = fs::read_dir(&root.0)?
                        .map(|entry| entry.unwrap().path())
                        .find(|path| {
                            path.file_name()
                                .unwrap()
                                .to_string_lossy()
                                .starts_with("steamvr.vrsettings.tmp-")
                        })
                        .expect("settings are staged by the final process check");
                    fs::remove_file(staged)?;
                }
                Ok(false)
            },
            |_| {},
        );
        assert_eq!(result, Err(HubDriverError::Write(io::ErrorKind::NotFound)));
        assert_eq!(fs::read(&settings)?, b"{}\n");
        if let Some(prior_record) = prior_record {
            assert_eq!(fs::read(&record)?, prior_record);
        } else {
            assert!(!record.exists());
            let enabled = json!({"driver_vive_ultimate_tracker": {"enable": true}});
            fs::write(&settings, enabled.to_string())?;
            driver.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
            driver.toggle(HubToggle::On, || Ok(false), |_| {}).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&fs::read(&settings)?)?,
                enabled
            );
        }
    }
    Ok(())
}
