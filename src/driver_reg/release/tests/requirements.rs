use super::*;

const CONTROL_C_EXIT: i32 = -1_073_741_510;

fn interrupted() -> DriverError {
    Failure::UtilityExit(Some(CONTROL_C_EXIT)).into()
}

#[test]
fn missing_exit_code_is_recorded_without_claiming_a_zero_exit() {
    let fixture = Fixture::new();
    let mut log = String::new();
    let audit = fixture
        .registration()
        .register_using(
            |_, action, path| {
                fixture.apply(action, path);
                Err(Failure::UtilityExit(None).into())
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert!(audit.changed);
    assert!(log.contains("adddriver 終了コード なし"));
    assert!(log.contains("adddriver成功 いいえ"));
    assert!(log.contains("成功（異常終了後の再確認）"));
    assert_private_log(&fixture, &log);
}

fn assert_private_log(fixture: &Fixture, log: &str) {
    assert_eq!(log.lines().count(), 1);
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
fn adding_an_unrelated_registration_does_not_invalidate_zero_or_abnormal_completion() {
    for abnormal in [false, true] {
        let fixture = Fixture::new();
        let additional = fixture.root.join("additional-driver");
        fixture.write(std::slice::from_ref(&fixture.other));
        let mut log = String::new();
        let mut calls = 0;
        let audit = fixture
            .registration()
            .register_using(
                |_, action, _| {
                    calls += 1;
                    assert_eq!(action, DriverAction::Register);
                    fixture.write(&[
                        fixture.current.clone(),
                        fixture.other.clone(),
                        additional.clone(),
                    ]);
                    if abnormal { Err(interrupted()) } else { Ok(()) }
                },
                |line| log = line.to_owned(),
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert!(audit.changed);
        assert_eq!(audit.removed, 0);
        assert!(log.contains("確認 成功"));
        if abnormal {
            assert!(log.contains("0xC000013A"));
            assert!(log.contains("復旧 あり"));
        }
        assert_private_log(&fixture, &log);
    }
}

#[test]
fn normal_completion_does_not_check_changes_or_comparison_of_unrelated_paths() {
    for replacement in [false, true] {
        let fixture = Fixture::new();
        let replacement_path = fixture.root.join("replacement-driver");
        fixture.write(std::slice::from_ref(&fixture.other));
        let mut log = String::new();
        let audit = fixture
            .registration()
            .register_with(
                |_, _, _| {
                    let mut after = vec![fixture.current.clone()];
                    if replacement {
                        after.push(replacement_path.clone());
                    }
                    fixture.write(&after);
                    Ok(())
                },
                |left, right| {
                    if left == fixture.other.to_str().unwrap()
                        || right == fixture.other.to_str().unwrap()
                    {
                        panic!("normal completion must not compare third-party registrations");
                    }
                    same_path(left, right)
                },
                |line| log = line.to_owned(),
            )
            .unwrap();
        assert!(audit.changed);
        assert!(log.contains("確認 成功"));
        assert_private_log(&fixture, &log);
    }
}

#[test]
fn prior_unclassified_registration_may_become_the_valid_current_driver() {
    let fixture = Fixture::new();
    let manifest = fixture.current.join("driver.vrdrivermanifest");
    fs::write(&manifest, "unreadable manifest").unwrap();
    fixture.write(&[fixture.current.clone(), fixture.other.clone()]);
    let mut log = String::new();
    let audit = fixture
        .registration()
        .register_using(
            |_, action, _| {
                assert_eq!(action, DriverAction::Register);
                fs::write(&manifest, r#"{"name":"openut"}"#).unwrap();
                Err(interrupted())
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert!(audit.changed);
    assert!(log.contains("確認 成功"));
    assert!(log.contains("復旧 あり"));
    assert_private_log(&fixture, &log);
}

#[test]
fn an_added_uncomparable_path_does_not_hide_preserved_original_registrations() {
    let fixture = Fixture::new();
    let extra = fixture.root.join("uncomparable-driver");
    fixture.write(std::slice::from_ref(&fixture.other));
    let mut log = String::new();
    let result = fixture.registration().register_with(
        |_, _, _| {
            fixture.write(&[
                extra.clone(),
                fixture.current.clone(),
                fixture.other.clone(),
            ]);
            Err(interrupted())
        },
        |left, right| {
            if right == extra.to_str().unwrap() {
                Err(CompareError::Unavailable)
            } else {
                same_path(left, right)
            }
        },
        |line| log = line.to_owned(),
    );
    assert!(result.unwrap().changed);
    assert!(log.contains("確認 成功"));
    assert_private_log(&fixture, &log);
}

#[test]
fn abnormal_completion_reports_each_failed_registration_condition_without_paths() {
    let cases = [
        "未登録",
        "現在の登録が重複",
        "旧OpenUT登録が残存",
        "他社登録が欠落",
    ];
    let mut diagnostics = Vec::new();
    for (index, &expected) in cases.iter().enumerate() {
        let fixture = Fixture::new();
        fixture.write(std::slice::from_ref(&fixture.other));
        let mut log = String::new();
        let result = fixture.registration().register_using(
            |_, _, _| {
                let after = match index {
                    0 => vec![fixture.other.clone()],
                    1 => vec![
                        fixture.current.clone(),
                        fixture.current.clone(),
                        fixture.other.clone(),
                    ],
                    2 => vec![
                        fixture.current.clone(),
                        fixture.old.clone(),
                        fixture.other.clone(),
                    ],
                    3 => vec![fixture.current.clone()],
                    _ => unreachable!(),
                };
                fixture.write(&after);
                Err(interrupted())
            },
            |line| log = line.to_owned(),
        );
        assert_eq!(
            result.unwrap_err().failure,
            Failure::UtilityExit(Some(CONTROL_C_EXIT))
        );
        assert!(log.contains("再確認 失敗"));
        assert!(log.contains(expected), "missing condition: {expected}");
        for &other in &cases {
            if other != expected {
                assert!(!log.contains(other));
            }
        }
        assert!(log.contains("adddriver"));
        assert!(log.contains("0xC000013A"));
        assert_private_log(&fixture, &log);
        diagnostics.push(log);
    }
    assert!(diagnostics.windows(2).all(|pair| pair[0] != pair[1]));
}

#[test]
fn failed_reads_and_comparisons_have_separate_path_free_diagnostics() {
    for missing in [false, true] {
        let fixture = Fixture::new();
        let mut log = String::new();
        let result = fixture.registration().register_using(
            |_, _, _| {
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
        assert!(log.contains("読取失敗"));
        assert!(!log.contains("パス比較失敗"));
        assert_private_log(&fixture, &log);
    }

    let fixture = Fixture::new();
    let changed = std::cell::Cell::new(false);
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
    assert!(result.is_err());
    assert!(log.contains("パス比較失敗"));
    assert!(!log.contains("読取失敗"));
    assert_private_log(&fixture, &log);
}

#[test]
fn successful_removal_count_and_observed_removals_are_recorded_separately() {
    let fixture = Fixture::new();
    let stale = fixture.root.join("missing/openut");
    fixture.write(&[
        fixture.current.clone(),
        fixture.old.clone(),
        stale.clone(),
        fixture.other.clone(),
    ]);
    let mut calls = Vec::new();
    let mut log = String::new();
    let audit = fixture
        .registration()
        .register_using(
            |_, action, path| {
                assert_eq!(action, DriverAction::Unregister);
                calls.push(path.to_owned());
                fixture.apply(action, path);
                if path == fixture.old {
                    Ok(())
                } else {
                    assert_eq!(path, stale);
                    Err(interrupted())
                }
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert_eq!(calls, [fixture.old.clone(), stale]);
    assert!(audit.changed);
    assert_eq!(audit.removed, 1);
    assert!(log.contains("外した数 1"));
    assert!(log.contains("実状態の解除数 2"));
    assert!(log.contains("adddriver成功 いいえ"));
    assert!(log.contains("removedriver"));
    assert!(log.contains("0xC000013A"));
    assert!(log.contains("復旧 あり"));
    assert_private_log(&fixture, &log);
}

#[test]
fn failed_spawn_stops_without_another_snapshot_or_remaining_command() {
    for failed_action in [DriverAction::Unregister, DriverAction::Register] {
        let fixture = Fixture::new();
        let mut before = vec![fixture.old.clone(), fixture.other.clone()];
        if failed_action == DriverAction::Unregister {
            before.push(fixture.root.join("another-missing/openut"));
        }
        fixture.write(&before);
        let registration = fixture.registration();
        let mut reads = 0;
        let mut calls = Vec::new();
        let mut log = String::new();
        let result = registration.register_with_snapshot(
            |_, action, path| {
                calls.push(action);
                if action == failed_action {
                    // Another process may modify the file. This cannot justify
                    // reading it after the requested utility failed to start.
                    fs::write(&fixture.registry, "changed by another process").unwrap();
                    Err(Failure::StartUtility(io::ErrorKind::PermissionDenied).into())
                } else {
                    fixture.apply(action, path);
                    Ok(())
                }
            },
            same_path,
            || {
                reads += 1;
                assert_eq!(reads, 1, "failed spawn must not reread registration");
                registration.snapshot()
            },
            |line| log = line.to_owned(),
        );
        assert_eq!(reads, 1);
        assert_eq!(
            calls,
            if failed_action == DriverAction::Unregister {
                vec![DriverAction::Unregister]
            } else {
                vec![DriverAction::Unregister, DriverAction::Register]
            }
        );
        assert_eq!(
            result.unwrap_err().failure,
            Failure::StartUtility(io::ErrorKind::PermissionDenied)
        );
        assert!(log.contains("再確認 未実施"));
        assert!(log.contains("確認 失敗"));
        assert_private_log(&fixture, &log);
    }
}
