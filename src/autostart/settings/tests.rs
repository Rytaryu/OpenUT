use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use super::*;

const FIRST: &str = r"C:\Program Files\Open UT\openut.exe";
const MOVED: &str = r"C:\Tools\OpenUT\openut.exe";

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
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
fn startup_repair_requires_a_present_mismatched_value_and_normal_manual_start() {
    let first = command_for(&wide(FIRST)).unwrap();
    let exact = RunValue::Command(first.clone());
    let moved = RunValue::Command(command_for(&wide(MOVED)).unwrap());
    let malformed = RunValue::Command(wide(r"C:\Tools\OpenUT\openut.exe --autostart"));

    for build in [Build::Normal, Build::Trial] {
        for launch in [DesktopLaunch::Manual, DesktopLaunch::Autostart] {
            for registered in [
                None,
                Some(&malformed),
                Some(&exact),
                Some(&moved),
                Some(&RunValue::Other),
            ] {
                let plan = startup(build, launch, registered, Some(&first));
                assert_eq!(plan.enabled, registered.is_some());
                assert_eq!(
                    plan.repair,
                    registered.is_some()
                        && registered != Some(&exact)
                        && build == Build::Normal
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
}

impl Registry for FakeRegistry {
    fn read_openut(&self) -> io::Result<Option<RunValue>> {
        permit(self.read_failure.get())?;
        Ok(self.values.borrow().get("OpenUT").cloned())
    }

    fn write_openut(&self, command: &[u16]) -> io::Result<()> {
        permit(self.write_failure.get())?;
        self.values
            .borrow_mut()
            .insert("OpenUT", RunValue::Command(command.to_vec()));
        Ok(())
    }

    fn remove_openut(&self) -> io::Result<()> {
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
fn startup_only_repairs_stale_values_after_a_manual_normal_launch() {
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
        for (build, launch) in [
            (Build::Normal, DesktopLaunch::Autostart),
            (Build::Trial, DesktopLaunch::Autostart),
            (Build::Trial, DesktopLaunch::Manual),
        ] {
            let (switch, repair_error) =
                Switch::start(&registry, build, launch, Some(&replacement));
            assert!(switch.enabled);
            assert_eq!(switch.error, None);
            assert_eq!(repair_error, None);
            assert_eq!(registry.read_openut().unwrap().as_ref(), Some(&original));
        }

        registry.write_failure.set(false);
        let (switch, repair_error) = Switch::start(
            &registry,
            Build::Normal,
            DesktopLaunch::Manual,
            Some(&replacement),
        );
        assert!(switch.enabled);
        assert_eq!(switch.error, None);
        assert_eq!(repair_error, None);
        assert_eq!(
            registry.read_openut().unwrap(),
            Some(RunValue::Command(replacement.clone()))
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
            Switch::start(&registry, Build::Normal, DesktopLaunch::Manual, expected);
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
    assert_eq!(too_long.error, Some(WRITE_FAILED));

    registry.write_failure.set(true);
    let denied = Switch::set(&registry, Some(&command), true);
    assert!(!denied.enabled);
    assert_eq!(denied.error, Some(WRITE_FAILED));

    registry.write_failure.set(false);
    assert!(Switch::set(&registry, Some(&command), true).enabled);
    registry.write_failure.set(true);
    let still_enabled = Switch::set(&registry, Some(&command), false);
    assert!(still_enabled.enabled);
    assert_eq!(still_enabled.error, Some(WRITE_FAILED));

    registry.read_failure.set(true);
    let unreadable = Switch::read(&registry);
    assert!(!unreadable.enabled);
    assert_eq!(unreadable.error, Some(READ_FAILED));
}
