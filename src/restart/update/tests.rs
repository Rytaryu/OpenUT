use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::*;
use crate::restart::ProcessHost;
use openut_runtime::exit::RESTART_EXIT;

fn original(arguments: &[&str]) -> Launch {
    let directory = std::env::temp_dir().join("synthetic previous working directory");
    Launch::from_parts(
        directory.join("old executable/OpenUT.exe"),
        arguments.iter().map(OsString::from).collect(),
        directory,
    )
}

fn plan(arguments: &[&str]) -> UpdateLaunch {
    UpdateLaunch::new(
        &original(arguments),
        &std::env::temp_dir().join("synthetic new version"),
        "0.1.0-beta.1",
    )
    .unwrap()
}

#[test]
fn update_preserves_arguments_with_an_absolute_config_and_a_new_working_directory() {
    let arguments = [
        "--record",
        "--config",
        "settings with spaces/config.toml",
        "--autostart",
    ];
    let launch = plan(&arguments);
    assert_eq!(launch.executable(), launch.directory().join("OpenUT.exe"));
    assert_eq!(launch.arguments()[0], "--record");
    assert_eq!(launch.arguments()[1], "--config");
    assert_eq!(
        launch.arguments()[2],
        original(&arguments)
            .directory()
            .join(arguments[2])
            .as_os_str()
    );
    assert_eq!(launch.arguments()[3], "--autostart");
    assert_ne!(launch.directory(), launch.original.directory());
    let absolute = std::env::temp_dir().join("synthetic-config.toml");
    let original = original(&[]);
    let with_config = Launch::from_parts(
        original.executable().to_owned(),
        vec!["--config".into(), absolute.clone().into_os_string()],
        original.directory().to_owned(),
    );
    let launch = UpdateLaunch::new(&with_config, launch.directory(), "0.1.0").unwrap();
    assert_eq!(launch.arguments()[1], absolute.as_os_str());
    assert!(UpdateLaunch::new(&original, Path::new("relative"), "0.1.0").is_err());
    assert!(UpdateLaunch::new(&original, launch.directory(), "bad version").is_err());
    assert!(
        UpdateLaunch::new(&self::original(&["--config"]), launch.directory(), "0.1.0").is_err()
    );
}

#[test]
fn update_launch_removes_restart_markers_instead_of_adding_a_generation() {
    let launch = plan(&[]);
    let command = launch.command();
    assert_eq!(command.get_program(), launch.executable().as_os_str());
    assert_eq!(command.get_current_dir(), Some(launch.directory()));
    let environment: BTreeMap<_, _> = command.get_envs().collect();
    assert_eq!(
        environment.get(OsStr::new(UPDATED_FROM_ENV)),
        Some(&Some(OsStr::new("0.1.0-beta.1")))
    );
    for name in [
        RESTARTED_ENV,
        "OPENUT_RESTART_SUPERVISOR",
        "OPENUT_RESTART_FOREGROUND_READY",
    ] {
        assert_eq!(environment.get(OsStr::new(name)), Some(&None));
    }
}

#[test]
fn update_marker_accepts_only_a_readable_semantic_version() {
    for value in [
        None,
        Some(OsStr::new("")),
        Some(OsStr::new("v0.1.0")),
        Some(OsStr::new("0.1.0\n")),
        Some(OsStr::new("not a version")),
    ] {
        assert_eq!(updated_from(value), None);
    }
    for value in ["0.1.0", "0.1.0-beta.2", "0.1.0+test"] {
        assert_eq!(updated_from(Some(OsStr::new(value))), Some(value));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        assert_eq!(updated_from(Some(&OsString::from_vec(vec![0xff]))), None);
    }
}

struct OldHost {
    events: Rc<RefCell<Vec<&'static str>>>,
    child_code: i32,
    spawns: usize,
}

impl ProcessHost for OldHost {
    type Child = ();

    fn spawn(&mut self, _: &Launch) -> io::Result<Self::Child> {
        self.events.borrow_mut().push("spawn current");
        self.spawns += 1;
        Ok(())
    }

    fn wait(&mut self, _: &mut Self::Child) -> io::Result<i32> {
        self.events.borrow_mut().push("wait current");
        Ok(self.child_code)
    }
}

struct Host {
    old: OldHost,
    fail: bool,
}

impl UpdateHost for Host {
    fn spawn_updated(&mut self, _: &UpdateLaunch) -> io::Result<()> {
        self.old.events.borrow_mut().push("spawn new");
        if self.fail {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "synthetic-private-path",
            ))
        } else {
            Ok(())
        }
    }

    fn restart_current(
        &mut self,
        launch: &Launch,
        restarted: bool,
        before_spawn: &mut dyn FnMut(),
    ) -> Result<i32, Failure> {
        super::super::after_close_with(launch, restarted, &mut self.old, before_spawn)
    }
}

fn host(events: &Rc<RefCell<Vec<&'static str>>>, fail: bool) -> Host {
    Host {
        old: OldHost {
            events: Rc::clone(events),
            child_code: 0,
            spawns: 0,
        },
        fail,
    }
}

fn observe(events: &Rc<RefCell<Vec<&'static str>>>, event: UpdateEvent) {
    events.borrow_mut().push(match event {
        UpdateEvent::StartingNew => "log new",
        UpdateEvent::StartFailed(failure) => {
            let message = start_failure_message(failure);
            assert!(message.starts_with("新しいバージョンを起動できませんでした\n"));
            assert!(message.ends_with("いまのバージョンで再起動します"));
            assert!(!message.contains("synthetic-private-path"));
            "show failure"
        }
        UpdateEvent::RestartingCurrent => "log current",
    });
}

#[test]
fn updated_process_starts_after_close_and_is_never_waited_for() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut host = host(&events, false);
    let result = close_and_launch_with(
        &plan(&[]),
        false,
        || {
            events.borrow_mut().push("closed");
            Ok(())
        },
        &mut host,
        |event| observe(&events, event),
    );
    assert_eq!(result, Ok(0));
    assert_eq!(*events.borrow(), ["closed", "log new", "spawn new"]);
    assert_eq!(host.old.spawns, 0);
}

#[test]
fn close_failure_does_not_start_either_version() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut host = host(&events, false);
    assert_eq!(
        close_and_launch_with(
            &plan(&[]),
            false,
            || Err(Failure::CloseTimedOut),
            &mut host,
            |event| observe(&events, event)
        ),
        Err(Failure::CloseTimedOut)
    );
    assert!(events.borrow().is_empty());
}

#[test]
fn spawn_failure_uses_the_existing_restart_path_and_safe_message() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut host = host(&events, true);
    let result = close_and_launch_with(
        &plan(&[]),
        false,
        || {
            events.borrow_mut().push("closed");
            Ok(())
        },
        &mut host,
        |event| observe(&events, event),
    );
    assert_eq!(result, Ok(0));
    assert_eq!(
        *events.borrow(),
        [
            "closed",
            "log new",
            "spawn new",
            "show failure",
            "log current",
            "spawn current",
            "wait current"
        ]
    );
    assert_eq!(host.old.spawns, 1);
}

#[test]
fn failed_updated_spawn_in_a_child_returns_restart_exit_to_its_original_parent() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut host = host(&events, true);
    assert_eq!(
        close_and_launch_with(
            &plan(&[]),
            true,
            || Ok(()),
            &mut host,
            |event| observe(&events, event)
        ),
        Ok(RESTART_EXIT)
    );
    assert_eq!(host.old.spawns, 0);
    assert_eq!(*events.borrow(), ["log new", "spawn new", "show failure"]);
}

#[test]
fn the_old_waiting_parent_ends_on_the_updated_childs_zero_without_resurrecting_it() {
    struct ParentHost {
        events: Rc<RefCell<Vec<&'static str>>>,
        spawns: usize,
    }
    impl ProcessHost for ParentHost {
        type Child = ();
        fn spawn(&mut self, _: &Launch) -> io::Result<Self::Child> {
            self.events.borrow_mut().push("parent spawns current");
            self.spawns += 1;
            assert_eq!(self.spawns, 1, "the old version must not be resurrected");
            Ok(())
        }
        fn wait(&mut self, _: &mut Self::Child) -> io::Result<i32> {
            self.events.borrow_mut().push("parent waits current");
            let mut child_host = host(&self.events, false);
            close_and_launch_with(
                &plan(&[]),
                true,
                || {
                    self.events.borrow_mut().push("child closed");
                    Ok(())
                },
                &mut child_host,
                |event| observe(&self.events, event),
            )
            .map_err(|_| io::Error::from(io::ErrorKind::Other))
        }
    }
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut host = ParentHost {
        events: Rc::clone(&events),
        spawns: 0,
    };
    assert_eq!(
        super::super::after_close_with(&original(&[]), false, &mut host, || {}),
        Ok(0)
    );
    assert_eq!(host.spawns, 1);
    assert_eq!(
        *events.borrow(),
        [
            "parent spawns current",
            "parent waits current",
            "child closed",
            "log new",
            "spawn new"
        ]
    );
}

#[test]
fn updated_early_error_uses_the_compiled_version_without_echoing_the_marker() {
    let mut messages = Vec::new();
    assert!(notify_early_error_with(
        Some(OsStr::new("9.9.9")),
        "設定を読み取れませんでした",
        |text| messages.push(text.to_owned())
    ));
    assert!(messages[0].starts_with(&format!(
        "OpenUT {}を起動できませんでした\n",
        crate::VERSION
    )));
    assert!(messages[0].contains("前のフォルダーのOpenUT.exeを開くと、前のバージョンを使えます"));
    assert!(!messages[0].contains("9.9.9"));
    assert!(!notify_early_error_with(
        Some(OsStr::new("not a version")),
        "notice",
        |_| panic!("invalid marker must be ignored")
    ));
}
