use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use super::*;

const FIRST: &str = r"C:\Program Files\Open UT\openut.exe";
const MOVED: &str = r"C:\Tools\OpenUT\openut.exe";

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn owns_command(command: &[u16], executable: &[u16]) -> bool {
    owns_command_with(command, executable, crate::windows_path::equal).unwrap()
}

#[test]
fn command_quotes_a_path_and_bounds_utf16_without_trial_arguments() {
    let expected = command_for(&wide(FIRST)).unwrap();
    assert_eq!(
        String::from_utf16(&expected).unwrap(),
        r#""C:\Program Files\Open UT\openut.exe" --autostart"#
    );
    let within = format!(r"C:\{}\openut.exe", "😀".repeat(116));
    let expected = command_for(&wide(&within)).unwrap();
    assert_eq!(expected.len(), 260);
    assert!(command_for(&wide(&format!("{within}x"))).is_none());
    assert!(command_for(&wide(r#"C:\bad"path\openut.exe"#)).is_none());
    assert!(command_for(&wide("openut.exe")).is_none());
}

#[test]
fn uninstall_matches_only_the_complete_executable_at_the_start_of_the_command() {
    for command in [
        r#""c:/PROGRAM FILES/Open UT/OpenUT.EXE" --autostart"#,
        r#"  "C:\Program Files\Open UT\openut.exe" --record --config "C:\Config\a.toml""#,
        r#""C:\Program Files\Open UT\openut.exe""#,
    ] {
        assert!(owns_command(&wide(command), &wide(FIRST)), "{command}");
    }
    for command in [
        r#""C:\other\openut.exe" --autostart"#,
        r#""C:\Program Files\Open UT\openut.exe.backup" --autostart"#,
        r#""C:\Program Files\Open UT\openut.exe"suffix"#,
        r#""C:\Program Files\Open UT\openut.exe --autostart"#,
        r"C:\Program Files\Open UT\openut.exe --autostart",
        r#"cmd.exe /c "C:\Program Files\Open UT\openut.exe""#,
        r#""OpenUT.exe" --autostart"#,
        "",
    ] {
        assert!(!owns_command(&wide(command), &wide(FIRST)), "{command}");
    }
    assert!(owns_command(
        &wide(r"c:/TOOLS/OpenUT/OpenUT.EXE --autostart"),
        &wide(MOVED)
    ));
    assert!(!owns_command(
        &wide(r"C:\Tools\OpenUT\openut.exe.other"),
        &wide(MOVED)
    ));
    assert!(!owns_command(&[0xd800], &wide(MOVED)));
    assert!(!owns_command(
        &wide(&format!("{MOVED}\0 --autostart")),
        &wide(MOVED)
    ));
}

#[test]
fn uninstall_removes_only_the_owned_run_value_and_propagates_io_errors() {
    let registry = FakeRegistry::default();
    let unrelated = RunValue::Command(wide("another application"));
    registry
        .values
        .borrow_mut()
        .insert("Other", unrelated.clone());
    for value in [
        None,
        Some(RunValue::Other),
        Some(RunValue::Command(command_for(&wide(MOVED)).unwrap())),
    ] {
        registry.values.borrow_mut().remove("OpenUT");
        if let Some(value) = value.clone() {
            registry.values.borrow_mut().insert("OpenUT", value);
        }
        registry.write_failure.set(true);
        assert!(!remove_owned(&registry, &wide(FIRST)).unwrap());
        assert_eq!(registry.read_openut().unwrap(), value);
    }
    registry.values.borrow_mut().insert(
        "OpenUT",
        RunValue::Command(command_for(&wide(FIRST)).unwrap()),
    );
    assert_eq!(
        remove_owned(&registry, &wide(FIRST)).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(registry.read_openut().unwrap().is_some());
    registry.write_failure.set(false);
    assert!(remove_owned(&registry, &wide(FIRST)).unwrap());
    assert_eq!(
        *registry.values.borrow(),
        BTreeMap::from([("Other", unrelated)])
    );
    registry.read_failure.set(true);
    assert_eq!(
        remove_owned(&registry, &wide(FIRST)).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn uninstall_unicode_ownership_and_removal_use_the_injected_comparison() {
    use crate::windows_path::tests::fixture_equal;

    let registry = FakeRegistry::default();
    for (registered, own, owned) in [
        (r"C:\Équipe\OpenUT.exe", r"c:/équipe/openut.exe", true),
        (r"C:\Ärea\OpenUT.exe", r"C:\ärea\OpenUT.exe", true),
        (r"C:\Straße\OpenUT.exe", r"C:\STRASSE\OpenUT.exe", false),
        (r"C:\ʏ\OpenUT.exe", r"C:\Y\OpenUT.exe", false),
        (r"C:\é\OpenUT.exe", "C:\\e\u{301}\\OpenUT.exe", false),
    ] {
        let command = command_for(&wide(registered)).unwrap();
        assert_eq!(
            owns_command_with(&command, &wide(own), fixture_equal),
            Ok(owned)
        );
        let original = RunValue::Command(command);
        registry
            .values
            .borrow_mut()
            .insert("OpenUT", original.clone());
        assert_eq!(
            remove_owned_with(&registry, &wide(own), fixture_equal).unwrap(),
            owned
        );
        assert_eq!(
            registry.read_openut().unwrap(),
            if owned { None } else { Some(original) }
        );
    }
}

#[test]
fn uninstall_comparison_failure_preserves_run_values_without_writing() {
    let registry = FakeRegistry::default();
    let original = RunValue::Command(command_for(&wide(FIRST)).unwrap());
    let unrelated = RunValue::Command(wide("another application"));
    registry
        .values
        .borrow_mut()
        .insert("OpenUT", original.clone());
    registry
        .values
        .borrow_mut()
        .insert("Other", unrelated.clone());
    let comparisons = Cell::new(0);
    let error = remove_owned_with(&registry, &wide(FIRST), |_, _| {
        comparisons.set(comparisons.get() + 1);
        Err(crate::windows_path::CompareError::Unavailable)
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert_eq!(comparisons.get(), 1);
    assert_eq!(registry.writes.get(), 0);
    assert_eq!(
        *registry.values.borrow(),
        BTreeMap::from([("OpenUT", original), ("Other", unrelated)])
    );
}

#[cfg(not(windows))]
#[test]
fn uninstall_does_not_guess_non_ascii_ordinal_case_without_windows() {
    let registry = FakeRegistry::default();
    let original = RunValue::Command(command_for(&wide(r"C:\Équipe\OpenUT.exe")).unwrap());
    registry
        .values
        .borrow_mut()
        .insert("OpenUT", original.clone());
    assert_eq!(
        owns_command_with(
            &command_for(&wide(r"C:\Équipe\OpenUT.exe")).unwrap(),
            &wide(r"C:\équipe\OpenUT.exe"),
            crate::windows_path::equal,
        ),
        Ok(false)
    );
    assert!(!remove_owned(&registry, &wide(r"C:\équipe\OpenUT.exe")).unwrap());
    assert_eq!(registry.writes.get(), 0);
    assert_eq!(registry.read_openut().unwrap(), Some(original));
}

#[cfg(windows)]
#[test]
fn uninstall_native_ordinal_comparison_controls_the_actual_run_value_removal() {
    let registry = FakeRegistry::default();
    for (registered, own, owned) in [
        (r"C:\Équipe\OpenUT.exe", r"c:/équipe/openut.exe", true),
        (r"C:\Ärea\OpenUT.exe", r"C:\ärea\OpenUT.exe", true),
        (r"C:\Straße\OpenUT.exe", r"C:\STRASSE\OpenUT.exe", false),
        (r"C:\ʏ\OpenUT.exe", r"C:\Y\OpenUT.exe", false),
        (r"C:\é\OpenUT.exe", "C:\\e\u{301}\\OpenUT.exe", false),
    ] {
        let command = command_for(&wide(registered)).unwrap();
        assert_eq!(
            owns_command_with(&command, &wide(own), crate::windows_path::equal),
            Ok(owned)
        );
        let original = RunValue::Command(command);
        registry
            .values
            .borrow_mut()
            .insert("OpenUT", original.clone());
        assert_eq!(remove_owned(&registry, &wide(own)).unwrap(), owned);
        assert_eq!(
            registry.read_openut().unwrap(),
            if owned { None } else { Some(original) }
        );
    }
}

#[test]
fn startup_repair_requires_a_present_mismatch_and_manual_launch() {
    let first = command_for(&wide(FIRST)).unwrap();
    let exact = RunValue::Command(first.clone());
    let moved = RunValue::Command(command_for(&wide(MOVED)).unwrap());
    let malformed = RunValue::Command(wide(r"C:\Tools\OpenUT\openut.exe --autostart"));

    for updated in [false, true] {
        for launch in [DesktopLaunch::Manual, DesktopLaunch::Autostart] {
            for registered in [
                None,
                Some(&malformed),
                Some(&exact),
                Some(&moved),
                Some(&RunValue::Other),
            ] {
                let plan = startup(launch, updated, registered, Some(&first));
                assert_eq!(plan.enabled, registered.is_some());
                assert_eq!(
                    plan.repair,
                    registered.is_some()
                        && registered != Some(&exact)
                        && launch == DesktopLaunch::Manual
                );
            }
        }
    }
}

#[derive(Default)]
struct FakeRegistry {
    values: RefCell<BTreeMap<&'static str, RunValue>>,
    read_failure: Cell<bool>,
    write_failure: Cell<bool>,
    writes: Cell<usize>,
}

impl Registry for FakeRegistry {
    fn read_openut(&self) -> io::Result<Option<RunValue>> {
        permit(self.read_failure.get())?;
        Ok(self.values.borrow().get("OpenUT").cloned())
    }

    fn write_openut(&self, command: &[u16]) -> io::Result<()> {
        self.writes.set(self.writes.get() + 1);
        permit(self.write_failure.get())?;
        self.values
            .borrow_mut()
            .insert("OpenUT", RunValue::Command(command.to_vec()));
        Ok(())
    }

    fn remove_openut(&self) -> io::Result<()> {
        self.writes.set(self.writes.get() + 1);
        permit(self.write_failure.get())?;
        self.values.borrow_mut().remove("OpenUT");
        Ok(())
    }
}

fn permit(failure: bool) -> io::Result<()> {
    if failure {
        Err(io::ErrorKind::PermissionDenied.into())
    } else {
        Ok(())
    }
}

#[test]
fn explicit_switch_changes_only_openut() {
    let registry = FakeRegistry::default();
    let unrelated = RunValue::Command(wide("another application"));
    registry
        .values
        .borrow_mut()
        .insert("Other", unrelated.clone());
    let command = command_for(&wide(FIRST)).unwrap();

    assert!(!Switch::read(&registry).enabled);
    assert!(Switch::set(&registry, Some(&command), true).enabled);
    assert_eq!(
        registry.read_openut().unwrap(),
        Some(RunValue::Command(command.clone()))
    );
    for present in [
        RunValue::Command(command.clone()),
        RunValue::Command(wide(r"C:\stale\openut.exe")),
        RunValue::Other,
    ] {
        registry.values.borrow_mut().insert("OpenUT", present);
        assert!(Switch::read(&registry).enabled);
        let switch = Switch::set(&registry, Some(&command), false);
        assert!(!switch.enabled);
        assert_eq!(switch.error, None);
        assert_eq!(
            *registry.values.borrow(),
            BTreeMap::from([("Other", unrelated.clone())])
        );
    }
}

#[test]
fn neither_ordinary_nor_first_updated_autostart_repairs_but_manual_launch_does() {
    let registry = FakeRegistry::default();
    let replacement = command_for(&wide(MOVED)).unwrap();
    for original in [
        RunValue::Command(command_for(&wide(FIRST)).unwrap()),
        RunValue::Command(wide(r"C:\Tools\OpenUT\openut.exe --autostart")),
        RunValue::Other,
    ] {
        registry
            .values
            .borrow_mut()
            .insert("OpenUT", original.clone());
        registry.write_failure.set(true);
        let (switch, repair_error) = Switch::start(
            &registry,
            DesktopLaunch::Autostart,
            false,
            Some(&replacement),
        );
        assert!(switch.enabled);
        assert_eq!(switch.error, None);
        assert_eq!(repair_error, None);
        assert_eq!(registry.read_openut().unwrap().as_ref(), Some(&original));

        registry.write_failure.set(false);
        for (launch, updated) in [
            (DesktopLaunch::Manual, false),
            (DesktopLaunch::Autostart, true),
        ] {
            registry
                .values
                .borrow_mut()
                .insert("OpenUT", original.clone());
            let (switch, repair_error) =
                Switch::start(&registry, launch, updated, Some(&replacement));
            assert!(switch.enabled);
            assert_eq!(switch.error, None);
            assert_eq!(repair_error, None);
            assert_eq!(
                registry.read_openut().unwrap(),
                Some(if launch == DesktopLaunch::Manual {
                    RunValue::Command(replacement.clone())
                } else {
                    original.clone()
                })
            );
        }
    }
}

#[test]
fn replaying_manual_start_update_and_later_autostart_keeps_the_new_registration() {
    let registry = FakeRegistry::default();
    let old = command_for(&wide(FIRST)).unwrap();
    let new = command_for(&wide(MOVED)).unwrap();
    registry
        .values
        .borrow_mut()
        .insert("OpenUT", RunValue::Command(old.clone()));
    for (at, launch, updated, expected, actual) in [
        (0, DesktopLaunch::Autostart, false, &new, &old),
        (10, DesktopLaunch::Manual, false, &new, &new),
        (20, DesktopLaunch::Autostart, true, &old, &new),
        (30, DesktopLaunch::Autostart, false, &new, &new),
    ] {
        let (_, error) = Switch::start(&registry, launch, updated, Some(expected));
        assert_eq!(error, None, "event at {at}");
        assert_eq!(
            registry.read_openut().unwrap(),
            Some(RunValue::Command(actual.clone())),
            "event at {at}"
        );
    }
}

#[test]
fn manual_startup_reports_repair_errors_separately_from_the_switch() {
    let registry = FakeRegistry::default();
    let replacement = command_for(&wide(MOVED)).unwrap();
    registry
        .values
        .borrow_mut()
        .insert("OpenUT", RunValue::Other);
    registry.write_failure.set(true);
    for (expected, failure) in [
        (
            Some(replacement.as_slice()),
            io::ErrorKind::PermissionDenied,
        ),
        (None, io::ErrorKind::InvalidInput),
    ] {
        let (switch, repair_error) =
            Switch::start(&registry, DesktopLaunch::Manual, false, expected);
        assert!(switch.enabled);
        assert_eq!(switch.error, None);
        assert_eq!(repair_error, Some(failure));
        assert_eq!(registry.read_openut().unwrap(), Some(RunValue::Other));
    }
}

#[test]
fn failures_report_the_error_and_keep_the_readable_state() {
    let registry = FakeRegistry::default();
    let command = command_for(&wide(FIRST)).unwrap();

    let too_long = Switch::set(&registry, None, true);
    assert!(!too_long.enabled);
    assert_eq!(too_long.error, Some(SwitchError::Write));

    registry.write_failure.set(true);
    let denied = Switch::set(&registry, Some(&command), true);
    assert!(!denied.enabled);
    assert_eq!(denied.error, Some(SwitchError::Write));

    registry.write_failure.set(false);
    assert!(Switch::set(&registry, Some(&command), true).enabled);
    registry.write_failure.set(true);
    let still_enabled = Switch::set(&registry, Some(&command), false);
    assert!(still_enabled.enabled);
    assert_eq!(still_enabled.error, Some(SwitchError::Write));

    registry.read_failure.set(true);
    let unreadable = Switch::read(&registry);
    assert!(!unreadable.enabled);
    assert_eq!(unreadable.error, Some(SwitchError::Read));
}
