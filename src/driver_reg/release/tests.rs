use super::*;

mod encoding;
#[cfg(windows)]
mod native;
mod recovery;
mod requirements;

fn entry(path: &str, exists: bool, name: Option<&str>) -> ExternalDriver {
    ExternalDriver {
        path: path.to_owned(),
        folder_exists: exists,
        manifest_name: name.map(str::to_owned),
    }
}

fn plan(drivers: &[ExternalDriver]) -> StartupPlan {
    startup_plan(
        true,
        drivers,
        "C:/New/OpenUT/openut",
        HubDriverState::Absent,
        true,
    )
}

#[test]
fn startup_table_handles_absent_current_and_other_installations() {
    let unavailable = startup_plan(false, &[], "", HubDriverState::Enabled, true);
    assert!(!unavailable.steamvr_available);
    assert!(!unavailable.registration.add);
    assert!(unavailable.registration.remove.is_empty());
    assert!(!unavailable.ask_hub_off);

    let missing = plan(&[]);
    assert!(missing.registration.add);
    let current = entry(r"c:\NEW\openut\OPENUT\\", true, Some("openut"));
    let unchanged = plan(std::slice::from_ref(&current));
    assert!(!unchanged.registration.add);
    assert!(unchanged.registration.remove.is_empty());

    let previous = entry("C:/Previous/openut", true, Some("openut"));
    let old = plan(&[current, previous.clone()]);
    assert!(old.registration.add);
    assert!(old.registration.remove == [previous.path]);
}

#[test]
fn classification_requires_a_manifest_or_a_missing_openut_folder() {
    let external = [
        entry("C:/moved/openut", false, None),
        entry("C:/unreadable/openut", true, None),
        entry("C:/other/openut", true, Some("another-driver")),
        entry("C:/missing/another-driver", false, None),
        entry(
            "C:/Hub/vive_ultimate_tracker",
            true,
            Some("vive_ultimate_tracker"),
        ),
        entry("C:/renamed/folder", true, Some("openut")),
    ];
    let result = plan(&external);
    assert!(result.registration.remove == [external[0].path.clone(), external[5].path.clone()]);
    assert!(result.registration.add);
    // Debug output is safe for a log even if a caller formats a startup plan.
    let debug = format!("{result:?}");
    for driver in &external {
        assert!(!debug.contains(&driver.path));
    }
}

#[test]
fn duplicate_and_equivalent_old_paths_are_removed_once_before_one_add() {
    let current = entry("C:/New/OpenUT/openut", true, Some("openut"));
    let duplicate = entry(r"c:\new\OpenUT\OPENUT\", true, Some("openut"));
    let old = entry("C:/OLD/openut", false, None);
    let old_again = entry(r"c:\old\OPENUT\", false, None);
    let result = plan(&[current, duplicate, old, old_again]);
    assert!(result.registration.add);
    assert!(result.registration.remove == ["C:/OLD/openut", "C:/New/OpenUT/openut"]);
}

#[test]
fn uninstall_plan_removes_only_this_installation_and_missing_openut_folders() {
    let own = "C:/New/OpenUT/openut";
    let external = [
        entry(r"c:\NEW\OpenUT\OPENUT\\", true, None),
        entry(own, true, Some("openut")),
        entry("C:/missing/openut", false, None),
        entry(r"c:\MISSING\OPENUT\", false, None),
        entry("C:/other/openut", true, Some("openut")),
        entry("C:/unreadable/openut", true, None),
        entry("C:/renamed/driver", true, Some("openut")),
        entry("C:/missing/other", false, None),
        entry("C:/Hub/vive_ultimate_tracker", false, None),
    ];
    let selected = uninstall_plan(&external, own);
    assert!(!selected.add);
    assert!(selected.remove == [external[0].path.clone(), external[2].path.clone()]);
}

fn fixture_compare(left: &str, right: &str) -> Result<bool, CompareError> {
    crate::windows_path::tests::fixture_equal(
        &left.encode_utf16().collect::<Vec<_>>(),
        &right.encode_utf16().collect::<Vec<_>>(),
    )
}

#[test]
fn unicode_fixture_selects_the_same_installation_and_deduplicates_stale_paths() {
    for (upper, lower) in [("Élodie", "élodie"), ("Ärea", "ärea")] {
        let own = format!("C:/{upper}/OpenUT/openut");
        let equivalent = format!(r"c:\{lower}\openut\OPENUT\");
        let current = entry(&equivalent, true, Some("openut"));
        let startup = startup_plan_with(
            true,
            std::slice::from_ref(&current),
            &own,
            HubDriverState::Absent,
            false,
            &mut fixture_compare,
        )
        .unwrap();
        assert!(!startup.registration.add);
        assert!(startup.registration.remove.is_empty());
        let own_twice = [current, entry(&own, true, Some("openut"))];
        let uninstall = uninstall_plan_with(&own_twice, &own, &mut fixture_compare).unwrap();
        assert!(uninstall.remove == [equivalent]);

        let stale_upper = format!("C:/{upper}/openut");
        let stale_lower = format!(r"c:\{lower}\OPENUT\");
        let stale = [
            entry(&stale_upper, false, None),
            entry(&stale_lower, false, None),
        ];
        let uninstall =
            uninstall_plan_with(&stale, "C:/different/openut", &mut fixture_compare).unwrap();
        assert!(uninstall.remove == [stale_upper]);
    }

    for (left, right) in [("ß", "SS"), ("ʏ", "Y"), ("é", "e\u{301}")] {
        let own = format!("C:/{left}/openut");
        let other = format!("C:/{right}/openut");
        let distinct = [entry(&other, true, Some("openut"))];
        assert!(
            uninstall_plan_with(&distinct, &own, &mut fixture_compare)
                .unwrap()
                .remove
                .is_empty()
        );
        let stale_distinct = [entry(&own, false, None), entry(&other, false, None)];
        assert_eq!(
            uninstall_plan_with(&stale_distinct, "C:/different/openut", &mut fixture_compare)
                .unwrap()
                .remove
                .len(),
            2
        );
    }
}

#[cfg(windows)]
#[test]
fn native_windows_plans_select_unicode_case_variants_without_expanding_sharp_s() {
    for (upper, lower) in [("Élodie", "élodie"), ("Ärea", "ärea")] {
        let own = format!("C:/{upper}/OpenUT/openut");
        let equivalent = format!(r"c:\{lower}\openut\OPENUT\");
        let current = entry(&equivalent, true, Some("openut"));
        let startup = startup_plan(
            true,
            std::slice::from_ref(&current),
            &own,
            HubDriverState::Absent,
            false,
        );
        assert!(!startup.registration.add);
        assert!(startup.registration.remove.is_empty());
        let current_twice = [current, entry(&own, true, Some("openut"))];
        assert!(uninstall_plan(&current_twice, &own).remove == [equivalent]);

        let stale_upper = format!("C:/{upper}/openut");
        let stale_lower = format!(r"c:\{lower}\OPENUT\");
        let stale = [
            entry(&stale_upper, false, None),
            entry(&stale_lower, false, None),
        ];
        assert!(uninstall_plan(&stale, "C:/different/openut").remove == [stale_upper]);
    }
    for (left, right) in [("ß", "SS"), ("ʏ", "Y"), ("é", "e\u{301}")] {
        let own = format!("C:/{left}/openut");
        let other = format!("C:/{right}/openut");
        assert!(
            uninstall_plan(&[entry(&other, true, Some("openut"))], &own)
                .remove
                .is_empty()
        );
        assert_eq!(
            uninstall_plan(
                &[entry(&own, false, None), entry(&other, false, None)],
                "C:/different/openut",
            )
            .remove
            .len(),
            2
        );
    }
}

#[cfg(not(windows))]
#[test]
fn non_windows_public_plans_retain_ascii_only_case_comparison() {
    let external = [entry("C:/élodie/openut", true, Some("openut"))];
    let own = "C:/Élodie/openut";
    let startup = startup_plan(true, &external, own, HubDriverState::Enabled, true);
    assert!(startup.steamvr_available);
    assert!(startup.registration.add);
    assert_eq!(startup.registration.remove, [external[0].path.clone()]);
    assert!(startup.ask_hub_off);
    assert!(uninstall_plan(&external, own).remove.is_empty());
}

#[test]
fn hub_prompt_truth_table_keeps_registration_separate() {
    for (state, ask, expected) in [
        (HubDriverState::Absent, false, false),
        (HubDriverState::Absent, true, false),
        (HubDriverState::Enabled, false, false),
        (HubDriverState::Enabled, true, true),
        (HubDriverState::Disabled, false, false),
        (HubDriverState::Disabled, true, false),
    ] {
        let result = startup_plan(true, &[], "C:/New/openut", state, ask);
        assert_eq!(result.ask_hub_off, expected);
        assert!(result.registration.add);
    }
}

struct Fixture {
    root: PathBuf,
    runtime: PathBuf,
    registry: PathBuf,
    current: PathBuf,
    old: PathBuf,
    other: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};

        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "openut-rel3-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(root.join("openvr")).unwrap();
        let runtime = root.join("runtime");
        fs::create_dir_all(runtime.join("bin/win64")).unwrap();
        fs::write(runtime.join("bin/win64/vrpathreg.exe"), []).unwrap();
        let current = root.join("new/openut");
        let old = root.join("old/openut");
        let other = root.join("Hub/vive_ultimate_tracker");
        for (path, name) in [
            (&current, "openut"),
            (&old, "openut"),
            (&other, "vive_ultimate_tracker"),
        ] {
            fs::create_dir_all(path).unwrap();
            fs::write(
                path.join("driver.vrdrivermanifest"),
                serde_json::json!({"name":name}).to_string(),
            )
            .unwrap();
        }
        let fixture = Self {
            registry: registry_path(&root),
            root,
            runtime,
            current,
            old,
            other,
        };
        fixture.write(&[]);
        fixture
    }

    fn write(&self, external: &[PathBuf]) {
        fs::write(
            &self.registry,
            serde_json::json!({"runtime":[self.runtime], "external_drivers":external}).to_string(),
        )
        .unwrap();
    }

    fn registration(&self) -> DriverRegistration {
        DriverRegistration::new(&self.root, &self.current.with_file_name("OpenUT.exe"))
    }

    fn apply(&self, action: DriverAction, path: &Path) {
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&self.registry).unwrap()).unwrap();
        let paths = value["external_drivers"].as_array_mut().unwrap();
        paths.retain(|item| !same_path(item.as_str().unwrap(), &path.to_string_lossy()).unwrap());
        if action == DriverAction::Register {
            paths.push(serde_json::Value::String(
                path.to_string_lossy().into_owned(),
            ));
        }
        fs::write(&self.registry, value.to_string()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn fake_utility_removes_old_before_adding_and_preserves_every_other_driver() {
    let fixture = Fixture::new();
    let stale = fixture.root.join("missing/openut");
    fixture.write(&[fixture.old.clone(), fixture.other.clone(), stale.clone()]);
    let mut calls = Vec::new();
    let mut log = String::new();
    let audit = fixture
        .registration()
        .register_using(
            |utility, action, path| {
                assert_eq!(utility, fixture.runtime.join("bin/win64/vrpathreg.exe"));
                calls.push((action, path.to_owned()));
                fixture.apply(action, path);
                Ok(())
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert_eq!(
        audit,
        RegistrationAudit {
            changed: true,
            removed: 2
        }
    );
    assert_eq!(
        calls,
        [
            (DriverAction::Unregister, fixture.old.clone()),
            (DriverAction::Unregister, stale),
            (DriverAction::Register, fixture.current.clone()),
        ]
    );
    let actual: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.registry).unwrap()).unwrap();
    let paths: Vec<_> = external_drivers(&actual).collect();
    assert_eq!(paths.len(), 2);
    assert!(
        paths
            .iter()
            .any(|path| same_path(path, &fixture.other.to_string_lossy()).unwrap())
    );
    assert!(log.contains("外した数 2"));
    assert!(!log.contains(&fixture.root.to_string_lossy().into_owned()));
}

#[test]
fn registry_reread_rejects_a_successful_command_that_did_not_change_registration() {
    let fixture = Fixture::new();
    let mut logged = String::new();
    let error = fixture
        .registration()
        .register_using(|_, _, _| Ok(()), |line| logged = line.to_owned())
        .unwrap_err();
    assert_eq!(error.failure, Failure::Verify);
    assert!(logged.contains("確認 失敗"));
    assert!(!logged.contains(&fixture.root.to_string_lossy().into_owned()));
    assert!(
        !error
            .to_string()
            .contains(&fixture.root.to_string_lossy().into_owned())
    );
}

#[test]
fn unreadable_manifest_is_retained_and_a_failed_remove_never_adds() {
    let fixture = Fixture::new();
    fs::write(fixture.other.join("driver.vrdrivermanifest"), "not json").unwrap();
    fixture.write(&[fixture.old.clone(), fixture.other.clone()]);
    let mut calls = Vec::new();
    let error = fixture
        .registration()
        .register_using(
            |_, action, path| {
                calls.push((action, path.to_owned()));
                Err(Failure::UtilityExit(Some(9)).into())
            },
            |_| {},
        )
        .unwrap_err();
    assert_eq!(error.failure, Failure::UtilityExit(Some(9)));
    assert_eq!(calls, [(DriverAction::Unregister, fixture.old.clone())]);
}

#[test]
fn uninstall_fake_utility_preserves_other_installations_and_rechecks_registration() {
    let fixture = Fixture::new();
    let stale = fixture.root.join("missing/openut");
    let unrelated = fixture.root.join("missing/other");
    fixture.write(&[
        fixture.current.clone(),
        fixture.current.clone(),
        fixture.old.clone(),
        fixture.other.clone(),
        stale.clone(),
        unrelated.clone(),
    ]);
    let mut calls = Vec::new();
    let mut log = String::new();
    let audit = fixture
        .registration()
        .uninstall_using(
            |utility, action, path| {
                assert_eq!(utility, fixture.runtime.join("bin/win64/vrpathreg.exe"));
                calls.push((action, path.to_owned()));
                fixture.apply(action, path);
                Ok(())
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert_eq!(
        calls,
        [
            (DriverAction::Unregister, fixture.current.clone()),
            (DriverAction::Unregister, stale),
        ]
    );
    assert_eq!(
        audit,
        RegistrationAudit {
            changed: true,
            removed: 2,
        }
    );
    let actual: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.registry).unwrap()).unwrap();
    let retained: Vec<_> = external_drivers(&actual).collect();
    assert_eq!(retained.len(), 3);
    for path in [&fixture.old, &fixture.other, &unrelated] {
        assert!(
            retained
                .iter()
                .any(|actual| same_path(actual, &path.to_string_lossy()).unwrap())
        );
    }
    assert!(log.contains("外した数 2"));
    assert!(!log.contains(&fixture.root.to_string_lossy().into_owned()));

    // A second snapshot has nothing left to remove and never invokes the utility.
    let unchanged = fixture
        .registration()
        .uninstall_using(|_, _, _| panic!("no selected registration"), |_| {})
        .unwrap();
    assert_eq!(
        unchanged,
        RegistrationAudit {
            changed: false,
            removed: 0,
        }
    );
}

#[test]
fn uninstall_rejects_a_successful_utility_that_left_a_selected_registration() {
    let fixture = Fixture::new();
    fixture.write(std::slice::from_ref(&fixture.current));
    let mut log = String::new();
    let error = fixture
        .registration()
        .uninstall_using(|_, _, _| Ok(()), |line| log = line.to_owned())
        .unwrap_err();
    assert_eq!(error.failure, Failure::Verify);
    assert!(log.contains("確認 失敗"));
    assert!(!log.contains(&fixture.root.to_string_lossy().into_owned()));
}

#[test]
fn uninstall_propagates_utility_and_registry_reread_failures() {
    let fixture = Fixture::new();
    let stale = fixture.root.join("missing/openut");
    fixture.write(&[fixture.current.clone(), stale]);
    let mut calls = 0;
    let error = fixture
        .registration()
        .uninstall_using(
            |_, _, _| {
                calls += 1;
                Err(Failure::UtilityExit(Some(8)).into())
            },
            |_| {},
        )
        .unwrap_err();
    assert_eq!(calls, 1);
    assert_eq!(error.failure, Failure::UtilityExit(Some(8)));

    fixture.write(std::slice::from_ref(&fixture.current));
    let error = fixture
        .registration()
        .uninstall_using(
            |_, _, _| {
                fs::write(&fixture.registry, "not json").unwrap();
                Ok(())
            },
            |_| {},
        )
        .unwrap_err();
    assert_eq!(error.failure, Failure::InvalidRegistry);
}

#[test]
fn comparison_failure_stops_every_mutating_registration_path_before_the_utility() {
    for operation in ["register", "unregister", "uninstall"] {
        let fixture = Fixture::new();
        let unavailable = fixture.root.join("unavailable/openut");
        fixture.write(&[fixture.current.clone(), unavailable]);
        let mut calls = 0;
        let mut execute = |_: &Path, _: DriverAction, _: &Path| {
            calls += 1;
            Ok(())
        };
        let mut compare = |left: &str, right: &str| {
            if left.contains("unavailable") {
                Err(CompareError::Unavailable)
            } else {
                fixture_compare(left, right)
            }
        };
        let mut log = String::new();
        let error = match operation {
            "register" => {
                fixture
                    .registration()
                    .register_with(&mut execute, &mut compare, |line| log = line.to_owned())
            }
            "unregister" => {
                fixture
                    .registration()
                    .unregister_with(&mut execute, &mut compare, |line| log = line.to_owned())
            }
            "uninstall" => {
                fixture
                    .registration()
                    .uninstall_with(&mut execute, &mut compare, |line| log = line.to_owned())
            }
            _ => unreachable!(),
        }
        .unwrap_err();
        assert_eq!(error.failure, Failure::Verify, "{operation}");
        assert_eq!(calls, 0, "{operation}");
        assert!(!log.contains(&fixture.root.to_string_lossy().into_owned()));
    }
}

#[test]
fn comparison_failure_during_registration_reread_is_never_success() {
    use std::cell::Cell;

    for operation in ["register", "unregister", "uninstall"] {
        let fixture = Fixture::new();
        fixture.write(std::slice::from_ref(&fixture.current));
        let mutated = Cell::new(false);
        let mut execute = |_: &Path, action: DriverAction, path: &Path| {
            fixture.apply(action, path);
            mutated.set(true);
            Ok(())
        };
        let mut compare = |left: &str, right: &str| {
            if mutated.get() {
                Err(CompareError::Unavailable)
            } else {
                fixture_compare(left, right)
            }
        };
        if operation == "register" {
            // Register must make a change before the reread can observe an unavailable comparator.
            fixture.write(std::slice::from_ref(&fixture.old));
        }
        let error = match operation {
            "register" => fixture
                .registration()
                .register_with(&mut execute, &mut compare, |_| {}),
            "unregister" => {
                fixture
                    .registration()
                    .unregister_with(&mut execute, &mut compare, |_| {})
            }
            "uninstall" => {
                fixture
                    .registration()
                    .uninstall_with(&mut execute, &mut compare, |_| {})
            }
            _ => unreachable!(),
        }
        .unwrap_err();
        assert!(mutated.get(), "{operation}");
        assert_eq!(error.failure, Failure::Verify, "{operation}");
    }
}

#[test]
fn uninstall_without_steamvr_is_a_noop_but_malformed_state_is_an_error() {
    let fixture = Fixture::new();
    let driver = fixture.registration();
    let no_execute = |_: &Path, _: DriverAction, _: &Path| -> Result<(), DriverError> {
        panic!("SteamVR is unavailable")
    };
    fs::remove_file(&fixture.registry).unwrap();
    assert_eq!(
        driver.uninstall_using(no_execute, |_| {}).unwrap(),
        RegistrationAudit {
            changed: false,
            removed: 0,
        }
    );
    for registry in [serde_json::json!({}), serde_json::json!({"runtime": []})] {
        fs::write(&fixture.registry, registry.to_string()).unwrap();
        assert_eq!(
            driver.uninstall_using(no_execute, |_| {}).unwrap().removed,
            0
        );
    }
    fixture.write(std::slice::from_ref(&fixture.current));
    fs::remove_file(fixture.runtime.join("bin/win64/vrpathreg.exe")).unwrap();
    assert_eq!(
        driver.uninstall_using(no_execute, |_| {}).unwrap().removed,
        0
    );

    for malformed in [
        "not json",
        "[]",
        r#"{"runtime":"missing"}"#,
        r#"{"runtime":["relative"]}"#,
        r#"{"runtime":[null]}"#,
    ] {
        fs::write(&fixture.registry, malformed).unwrap();
        assert!(driver.uninstall_using(no_execute, |_| {}).is_err());
    }
    fs::remove_file(&fixture.registry).unwrap();
    fs::create_dir(&fixture.registry).unwrap();
    assert!(driver.uninstall_using(no_execute, |_| {}).is_err());
}

#[test]
fn startup_replay_rechecks_each_registry_instead_of_remembering_first_launch() {
    let fixture = Fixture::new();
    let driver = fixture.registration();
    assert!(
        driver
            .inspect(HubDriverState::Enabled, true)
            .registration
            .add
    );
    driver
        .register_using(
            |_, action, path| {
                fixture.apply(action, path);
                Ok(())
            },
            |_| {},
        )
        .unwrap();
    let current = driver.inspect(HubDriverState::Enabled, true);
    assert!(!current.registration.add);
    assert!(current.ask_hub_off);
    let declined = driver.inspect(HubDriverState::Enabled, false);
    assert!(!declined.ask_hub_off);
    fixture.write(std::slice::from_ref(&fixture.old));
    let moved = driver.inspect(HubDriverState::Disabled, true);
    assert!(moved.registration.add);
    assert_eq!(moved.registration.remove.len(), 1);
    assert!(!moved.ask_hub_off);
    driver
        .register_using(
            |_, action, path| {
                fixture.apply(action, path);
                Ok(())
            },
            |_| {},
        )
        .unwrap();
    fs::remove_file(fixture.runtime.join("bin/win64/vrpathreg.exe")).unwrap();
    assert!(
        !driver
            .inspect(HubDriverState::Enabled, true)
            .steamvr_available
    );
}

#[test]
fn typed_hub_state_reads_registration_and_enable_on_each_request() {
    use crate::steamvr_settings::{HubDriver, HubDriverError};

    let fixture = Fixture::new();
    let driver = HubDriver::new(&fixture.root, &fixture.current.with_file_name("OpenUT.exe"));
    // No registered Hub driver needs neither a settings file nor an enable flag.
    assert_eq!(driver.state().unwrap(), HubDriverState::Absent);
    let config = fixture.root.join("config");
    fs::create_dir(&config).unwrap();
    fs::write(
        &fixture.registry,
        serde_json::json!({
            "runtime": [fixture.runtime],
            "external_drivers": [fixture.other],
            "config": [config],
        })
        .to_string(),
    )
    .unwrap();
    let path = config.join("steamvr.vrsettings");
    for settings in [
        serde_json::json!({}),
        serde_json::json!({"driver_vive_ultimate_tracker": {}}),
        serde_json::json!({"driver_vive_ultimate_tracker": {"enable": true}}),
    ] {
        fs::write(&path, settings.to_string()).unwrap();
        assert_eq!(driver.state().unwrap(), HubDriverState::Enabled);
        assert!(driver.startup_notice().is_some());
    }
    fs::write(
        &path,
        r#"{"driver_vive_ultimate_tracker":{"enable":false}}"#,
    )
    .unwrap();
    assert_eq!(driver.state().unwrap(), HubDriverState::Disabled);
    assert!(driver.startup_notice().is_none());
    fs::write(
        &path,
        r#"{"driver_vive_ultimate_tracker":{"enable":"false"}}"#,
    )
    .unwrap();
    assert_eq!(driver.state(), Err(HubDriverError::InvalidSettings));
    assert!(driver.startup_notice().is_none());
}
