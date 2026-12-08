use super::*;

const CONTROL_C_EXIT: i32 = -1_073_741_510;

fn interrupted() -> DriverError {
    Failure::UtilityExit(Some(CONTROL_C_EXIT)).into()
}

fn registered_paths(fixture: &Fixture) -> Vec<String> {
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(&fixture.registry).unwrap()).unwrap();
    external_drivers(&value).map(str::to_owned).collect()
}

fn assert_current_and_other(fixture: &Fixture) {
    let actual = registered_paths(fixture);
    assert_eq!(actual.len(), 2);
    for path in [&fixture.current, &fixture.other] {
        assert!(
            actual
                .iter()
                .any(|value| same_path(value, &path.to_string_lossy()).unwrap())
        );
    }
}

fn assert_private_paths_absent(fixture: &Fixture, log: &str) {
    for path in [
        &fixture.root,
        &fixture.current,
        &fixture.old,
        &fixture.other,
    ] {
        assert!(
            !log.contains(path.to_str().unwrap()),
            "a local path reached the audit log"
        );
    }
}

#[test]
fn interrupted_migration_replays_as_verified_success_then_two_noop_starts() {
    // Reproduce the reported sequence with synthetic registrations: migrate,
    // change the registry before abnormal adddriver exit, then inspect twice.
    let fixture = Fixture::new();
    fixture.write(&[fixture.old.clone(), fixture.other.clone()]);
    let mut calls = Vec::new();
    let mut log = String::new();
    let audit = fixture
        .registration()
        .register_using(
            |_, action, path| {
                calls.push((action, path.to_owned()));
                fixture.apply(action, path);
                match action {
                    DriverAction::Register => Err(interrupted()),
                    DriverAction::Unregister => Ok(()),
                }
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert_eq!(
        calls,
        [
            (DriverAction::Unregister, fixture.old.clone()),
            (DriverAction::Register, fixture.current.clone()),
        ]
    );
    assert_eq!(
        audit,
        RegistrationAudit {
            changed: true,
            removed: 1
        }
    );
    assert_current_and_other(&fixture);
    assert!(log.contains("adddriver"));
    assert!(log.contains(&CONTROL_C_EXIT.to_string()));
    assert!(log.contains("再確認 成功"));
    assert!(log.contains("復旧 あり"));
    assert_private_paths_absent(&fixture, &log);

    for _ in 0..2 {
        let plan = fixture
            .registration()
            .inspect(HubDriverState::Disabled, true);
        assert!(!plan.registration.add);
        assert!(plan.registration.remove.is_empty());
        let audit = fixture
            .registration()
            .register_using(
                |_, _, _| panic!("an already registered installation must not invoke vrpathreg"),
                |line| log = line.to_owned(),
            )
            .unwrap();
        assert_eq!(
            audit,
            RegistrationAudit {
                changed: false,
                removed: 0
            }
        );
        assert!(log.contains("確認 成功"));
        assert_current_and_other(&fixture);
        assert_private_paths_absent(&fixture, &log);
    }
}

#[test]
fn initial_registration_is_verified_for_zero_and_interrupted_exit() {
    for code in [None, Some(CONTROL_C_EXIT), Some(7)] {
        let fixture = Fixture::new();
        fixture.write(std::slice::from_ref(&fixture.other));
        let mut calls = 0;
        let audit = fixture
            .registration()
            .register_using(
                |_, action, path| {
                    calls += 1;
                    assert_eq!(action, DriverAction::Register);
                    fixture.apply(action, path);
                    code.map_or(Ok(()), |code| Err(Failure::UtilityExit(Some(code)).into()))
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            audit,
            RegistrationAudit {
                changed: true,
                removed: 0
            }
        );
        assert_current_and_other(&fixture);
    }
}

#[test]
fn interrupted_add_without_registry_change_remains_a_failure() {
    let fixture = Fixture::new();
    fixture.write(std::slice::from_ref(&fixture.other));
    let before = registered_paths(&fixture);
    let mut log = String::new();
    let error = fixture
        .registration()
        .register_using(
            |_, action, _| {
                assert_eq!(action, DriverAction::Register);
                Err(interrupted())
            },
            |line| log = line.to_owned(),
        )
        .unwrap_err();
    assert_eq!(error.failure, Failure::UtilityExit(Some(CONTROL_C_EXIT)));
    assert_eq!(registered_paths(&fixture), before);
    assert!(log.contains("adddriver"));
    assert!(log.contains("確認 失敗"));
    assert!(log.contains(&CONTROL_C_EXIT.to_string()));
    assert_private_paths_absent(&fixture, &log);
}

#[test]
fn failed_remove_never_proceeds_to_add_even_if_the_old_entry_was_removed() {
    for changed in [false, true] {
        let fixture = Fixture::new();
        fixture.write(&[fixture.old.clone(), fixture.other.clone()]);
        let mut calls = Vec::new();
        let mut log = String::new();
        let error = fixture
            .registration()
            .register_using(
                |_, action, path| {
                    calls.push((action, path.to_owned()));
                    assert_eq!(action, DriverAction::Unregister);
                    if changed {
                        fixture.apply(action, path);
                    }
                    Err(interrupted())
                },
                |line| log = line.to_owned(),
            )
            .unwrap_err();
        assert_eq!(error.failure, Failure::UtilityExit(Some(CONTROL_C_EXIT)));
        assert_eq!(calls, [(DriverAction::Unregister, fixture.old.clone())]);
        assert_eq!(
            registered_paths(&fixture).len(),
            if changed { 1 } else { 2 }
        );
        assert!(log.contains("removedriver"));
        assert!(log.contains("確認 失敗"));
        assert_private_paths_absent(&fixture, &log);
    }
}

#[test]
fn interrupted_remove_recovers_only_when_the_complete_target_state_is_already_present() {
    for stale_remains in [false, true] {
        let fixture = Fixture::new();
        let stale = fixture.root.join("missing/openut");
        let mut initial = vec![
            fixture.current.clone(),
            fixture.old.clone(),
            fixture.other.clone(),
        ];
        if stale_remains {
            initial.push(stale);
        }
        fixture.write(&initial);
        let mut calls = 0;
        let result = fixture.registration().register_using(
            |_, action, path| {
                calls += 1;
                assert_eq!(action, DriverAction::Unregister);
                assert_eq!(path, fixture.old);
                fixture.apply(action, path);
                Err(interrupted())
            },
            |_| {},
        );
        assert_eq!(calls, 1);
        if stale_remains {
            assert!(result.is_err());
        } else {
            assert_eq!(
                result.unwrap(),
                RegistrationAudit {
                    changed: true,
                    removed: 0
                }
            );
            assert_current_and_other(&fixture);
        }
    }
}

#[test]
fn interrupted_add_cannot_recover_duplicate_current_or_retained_old_registration() {
    for duplicate in [true, false] {
        let fixture = Fixture::new();
        fixture.write(std::slice::from_ref(&fixture.other));
        let result = fixture.registration().register_using(
            |_, action, _| {
                assert_eq!(action, DriverAction::Register);
                let second = if duplicate {
                    fixture.current.clone()
                } else {
                    fixture.old.clone()
                };
                fixture.write(&[fixture.current.clone(), second, fixture.other.clone()]);
                Err(interrupted())
            },
            |_| {},
        );
        assert!(result.is_err());
        assert_eq!(registered_paths(&fixture).len(), 3);
    }
}

#[test]
fn interrupted_add_with_unreadable_or_missing_registry_is_not_success() {
    for missing in [false, true] {
        let fixture = Fixture::new();
        let mut log = String::new();
        let result = fixture.registration().register_using(
            |_, action, path| {
                fixture.apply(action, path);
                if missing {
                    fs::remove_file(&fixture.registry).unwrap();
                } else {
                    fs::write(&fixture.registry, "malformed registry").unwrap();
                }
                Err(interrupted())
            },
            |line| log = line.to_owned(),
        );
        assert!(result.is_err());
        assert!(log.contains("再確認 失敗"));
        assert!(log.contains("確認 失敗"));
        assert_private_paths_absent(&fixture, &log);
    }
}

#[test]
fn comparison_failure_after_interrupted_add_is_never_treated_as_recovery() {
    use std::cell::Cell;
    let fixture = Fixture::new();
    let changed = Cell::new(false);
    let mut log = String::new();
    let result = fixture.registration().register_with(
        |_, action, path| {
            fixture.apply(action, path);
            changed.set(true);
            Err(interrupted())
        },
        |left, right| {
            if changed.get() {
                Err(CompareError::Unavailable)
            } else {
                fixture_compare(left, right)
            }
        },
        |line| log = line.to_owned(),
    );
    assert!(changed.get());
    assert!(result.is_err());
    assert!(log.contains("再確認 失敗"));
    assert_private_paths_absent(&fixture, &log);
}

#[test]
fn a_spawn_error_is_not_reclassified_as_success_even_if_registry_is_already_updated() {
    let fixture = Fixture::new();
    let error = fixture
        .registration()
        .register_using(
            |_, action, path| {
                fixture.apply(action, path);
                Err(Failure::StartUtility(io::ErrorKind::PermissionDenied).into())
            },
            |_| {},
        )
        .unwrap_err();
    assert_eq!(
        error.failure,
        Failure::StartUtility(io::ErrorKind::PermissionDenied)
    );
}

#[test]
fn third_party_registration_preservation_is_checked_only_after_abnormal_exit() {
    for interrupted_exit in [false, true] {
        let fixture = Fixture::new();
        fixture.write(std::slice::from_ref(&fixture.other));
        let result = fixture.registration().register_using(
            |_, action, _| {
                assert_eq!(action, DriverAction::Register);
                fixture.write(std::slice::from_ref(&fixture.current));
                if interrupted_exit {
                    Err(interrupted())
                } else {
                    Ok(())
                }
            },
            |_| {},
        );
        if interrupted_exit {
            assert!(result.is_err());
        } else {
            assert!(result.is_ok());
        }
    }
}
