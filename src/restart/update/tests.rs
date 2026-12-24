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
        &std::env::temp_dir()
            .join("synthetic updates")
            .join("OpenUT-0.2.0-windows-x64-setup.exe"),
        "0.1.0-beta.1",
        "0.2.0",
    )
    .unwrap()
}

#[test]
fn installer_arguments_preserve_values_and_resolve_config_from_the_original_directory() {
    let arguments = [
        "--record",
        "--config",
        "settings with spaces/config.toml",
        "--autostart",
    ];
    let launch = plan(&arguments);
    assert_eq!(
        launch.executable(),
        launch
            .directory()
            .join("OpenUT-0.2.0-windows-x64-setup.exe")
    );
    assert_eq!(
        &launch.arguments()[..4],
        ["/SILENT", "/NOCANCEL", "/NORESTART", "/SP-"]
    );
    let mut log = OsString::from("/LOG=");
    log.push(launch.directory().join("setup-0.2.0.log"));
    assert_eq!(launch.arguments()[4], log);
    assert_eq!(launch.arguments()[5], "/OPENUTUPDATE=0.1.0-beta.1");
    let mut config = OsString::from("/OPENUTCONFIG=");
    config.push(original(&arguments).directory().join(arguments[2]));
    assert_eq!(launch.arguments()[6], config);
    assert_eq!(launch.arguments()[7], "/OPENUTAUTOSTART=1");
    assert!(!launch.arguments().iter().any(|value| value.to_string_lossy().contains("RECORD") || value == "/SUPPRESSMSGBOXES"));
    assert_ne!(launch.directory(), launch.original.directory());
    let absolute = std::env::temp_dir().join("synthetic-config.toml");
    let original = original(&[]);
    let with_config = Launch::from_parts(
        original.executable().to_owned(),
        vec!["--config".into(), absolute.clone().into_os_string()],
        original.directory().to_owned(),
    );
    let launch = UpdateLaunch::new(&with_config, launch.executable(), "0.1.0", "0.2.0").unwrap();
    let mut expected = OsString::from("/OPENUTCONFIG=");
    expected.push(&absolute);
    assert_eq!(launch.arguments()[6], expected);
    assert!(UpdateLaunch::new(&original, Path::new("relative"), "0.1.0", "0.2.0").is_err());
    assert!(UpdateLaunch::new(&original, launch.executable(), "bad version", "0.2.0").is_err());
    assert!(
        UpdateLaunch::new(
            &self::original(&["--config"]),
            launch.executable(),
            "0.1.0",
            "0.2.0"
        )
        .is_err()
    );
    for arguments in [
        ["--autostart", "--autostart"],
        ["--bogus", "value"],
        ["--updated-from", "0.1.0"],
    ] {
        assert!(
            UpdateLaunch::new(
                &self::original(&arguments),
                launch.executable(),
                "0.1.0",
                "0.2.0"
            )
            .is_err()
        );
    }
}

#[test]
fn update_launch_removes_restart_markers_instead_of_adding_a_generation() {
    let launch = plan(&[]);
    let command = launch.command();
    assert_eq!(command.get_program(), launch.executable().as_os_str());
    assert_eq!(command.get_current_dir(), Some(launch.directory()));
    let environment: BTreeMap<_, _> = command.get_envs().collect();
    assert_eq!(environment.get(OsStr::new(UPDATED_FROM_ENV)), Some(&None));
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

#[test]
fn legacy_environment_marker_does_not_activate_updated_startup() {
    // The CI/command harness can set the legacy variable without mutating this
    // process's environment or initializing the one-shot startup state.
    assert!(!is_updated());
}

#[test]
fn startup_consumes_one_marker_and_preserves_only_the_restartable_flags() {
    let invalid_config = ["--config", "--updated-from", "0.1.0", "synthetic.toml"];
    let parsed = parse_startup(invalid_config.map(OsString::from).to_vec()).unwrap();
    assert_eq!(parsed.previous_version, None);
    assert_eq!(parsed.arguments, invalid_config);
    for arguments in [
        vec![
            "--updated-from",
            "0.1.0",
            "--autostart",
            "--config",
            "synthetic 日本語/settings.toml",
        ],
        vec![
            "--autostart",
            "--updated-from",
            "0.1.0",
            "--config",
            "synthetic 日本語/settings.toml",
        ],
        vec![
            "--autostart",
            "--config",
            "synthetic 日本語/settings.toml",
            "--updated-from",
            "0.1.0",
        ],
    ] {
        let parsed = parse_startup(arguments.into_iter().map(OsString::from).collect()).unwrap();
        assert_eq!(parsed.previous_version.as_deref(), Some("0.1.0"));
        assert_eq!(
            parsed.arguments,
            ["--autostart", "--config", "synthetic 日本語/settings.toml"]
        );
        let original = original(&[]);
        let launch = Launch::from_parts(
            original.executable().to_owned(),
            parsed.arguments,
            original.directory().to_owned(),
        );
        assert!(
            !launch
                .arguments()
                .iter()
                .any(|argument| argument == "--updated-from")
        );
        assert!(UpdateLaunch::new(&launch, plan(&[]).executable(), "0.1.0", "0.2.0").is_ok());
    }
    for value in ["", "not a version", "v0.1.0", "0.1.0\n"] {
        let parsed = parse_startup(vec![
            "--updated-from".into(),
            value.into(),
            "--autostart".into(),
        ])
        .unwrap();
        assert_eq!(parsed.previous_version, None);
        assert_eq!(parsed.arguments, ["--autostart"]);
    }
    let ordinary = parse_startup(vec!["--autostart".into()]).unwrap();
    assert_eq!(ordinary.previous_version, None);
    for arguments in [
        vec!["--updated-from"],
        vec!["--updated-from", "--autostart"],
        vec!["--updated-from", "0.1.0", "--updated-from", "0.1.1"],
        vec!["--updated-from", "invalid", "--updated-from", "0.1.1"],
        vec!["--log-watch", "--updated-from", "0.1.0"],
    ] {
        assert!(parse_startup(arguments.into_iter().map(OsString::from).collect()).is_err());
    }
}

#[cfg(windows)]
#[test]
fn drive_relative_config_is_not_forwarded_as_an_absolute_installer_value() {
    let installer = plan(&[]);
    for value in [r"C:relative.toml", r"\root-relative.toml"] {
        let launch = UpdateLaunch::new(
            &original(&["--config", value]),
            installer.executable(),
            "0.1.0",
            "0.2.0",
        );
        if let Ok(launch) = launch {
            let value = launch
                .arguments()
                .iter()
                .find_map(|value| value.to_str()?.strip_prefix("/OPENUTCONFIG="))
                .unwrap();
            assert!(Path::new(value).is_absolute());
        }
    }
}

#[cfg(windows)]
#[test]
#[ignore = "the Windows CI prepares and executes the fixed Inno Setup probe explicitly"]
fn installer_arguments_round_trip_through_inno() {
    let installer = PathBuf::from(
        std::env::var_os("OPENUT_INNO_ARGV_PROBE")
            .expect("CI must prepare the actual Inno Setup probe"),
    );
    let result = PathBuf::from(
        std::env::var_os("OPENUT_ARGV_PROBE_RESULT")
            .expect("CI must provide the private capture file"),
    );
    if result.exists() {
        std::fs::remove_file(&result).unwrap();
    }
    let previous_directory = result.parent().unwrap().join("previous working directory");
    let config = previous_directory
        .join("日本語 settings")
        .join("config.toml");
    let original = Launch::from_parts(
        previous_directory.join("OpenUT.exe"),
        vec![
            "--autostart".into(),
            "--config".into(),
            config.clone().into_os_string(),
            "--record".into(),
        ],
        previous_directory,
    );
    let launch = UpdateLaunch::new(&original, &installer, "0.1.0-beta.1", "0.1.0-beta.2").unwrap();
    assert!(
        launch.directory().to_str().unwrap().contains(' '),
        "the actual log path must contain spaces"
    );
    // Waiting is test-only. The production SystemHost drops Child immediately.
    let mut child = launch.command().spawn().unwrap();
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() >= std::time::Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the no-install Inno Setup probe did not finish within 30 seconds");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(
        status.code(),
        Some(1),
        "the probe must abort before installation"
    );
    let bytes = std::fs::read(result).unwrap();
    let capture: serde_json::Value =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).unwrap();
    let expected = launch
        .arguments()
        .iter()
        .map(|value| value.to_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(capture["arguments"], serde_json::json!(expected));
    assert_eq!(capture["options"]["config"], config.to_str().unwrap());
    assert_eq!(
        capture["options"]["log"],
        launch
            .directory()
            .join("setup-0.1.0-beta.2.log")
            .to_str()
            .unwrap()
    );
    assert_eq!(capture["options"]["autostart"], "1");
    assert_eq!(capture["options"]["update"], "0.1.0-beta.1");
    assert_eq!(
        capture["updated_arguments"],
        format!(
            "--updated-from \"0.1.0-beta.1\" --autostart --config \"{}\"",
            config.display()
        )
    );
    assert!(
        !expected
            .iter()
            .any(|value| value.contains("RECORD") || value.contains("SUPPRESSMSGBOXES"))
    );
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
            assert!(message.starts_with("インストーラーを起動できませんでした\n"));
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
fn an_invalid_installer_plan_closes_then_uses_the_same_current_version_fallback() {
    for restarted in [false, true] {
        let events = Rc::new(RefCell::new(Vec::new()));
        let original = original(&[]);
        let invalid =
            UpdateLaunch::new(&original, Path::new("relative-setup.exe"), "0.1.0", "0.2.0");
        assert!(invalid.is_err());
        let mut host = host(&events, false);
        let result = close_and_launch_planned_with(
            &original,
            invalid,
            restarted,
            || {
                events.borrow_mut().push("closed");
                Ok(())
            },
            &mut host,
            |event| {
                if matches!(event, UpdateEvent::StartFailed(_)) {
                    events.borrow_mut().push("retarget handoff");
                }
                observe(&events, event);
            },
        );
        assert_eq!(result, Ok(if restarted { RESTART_EXIT } else { 0 }));
        let mut expected = vec!["closed", "retarget handoff", "show failure"];
        if !restarted {
            expected.extend(["log current", "spawn current", "wait current"]);
        }
        assert_eq!(*events.borrow(), expected);
        assert_eq!(host.old.spawns, usize::from(!restarted));
    }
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
fn installer_failure_message_keeps_reason_lines_without_close_timeout_details() {
    for (failure, reason) in [
        (
            Failure::Spawn {
                kind: io::ErrorKind::NotFound,
                code: Some(2),
            },
            Some("インストーラーが見つかりません"),
        ),
        (
            Failure::Wait {
                kind: io::ErrorKind::PermissionDenied,
                code: Some(5),
            },
            Some("インストーラーへのアクセスが拒否されました"),
        ),
        (
            Failure::Spawn {
                kind: io::ErrorKind::Other,
                code: Some(123),
            },
            Some("エラーコード 123"),
        ),
        (
            Failure::Wait {
                kind: io::ErrorKind::Other,
                code: None,
            },
            None,
        ),
        (Failure::CloseTimedOut, None),
    ] {
        let message = start_failure_message(failure);
        let mut expected = vec!["インストーラーを起動できませんでした"];
        expected.extend(reason);
        expected.push("いまのバージョンで再起動します");
        assert_eq!(message.lines().collect::<Vec<_>>(), expected);
        assert!(!message.contains("ドングルとの接続を閉じられませんでした"));
    }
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
    assert_eq!(
        messages[0].lines().collect::<Vec<_>>(),
        [
            format!("OpenUT {}を起動できませんでした", crate::VERSION),
            "設定を読み取れませんでした".to_owned(),
            "前のバージョンに戻すときは、GitHub Releasesのページから前のバージョンをインストールしてください".to_owned(),
        ]
    );
    assert!(!messages[0].contains("9.9.9"));
    assert!(!notify_early_error_with(
        Some(OsStr::new("not a version")),
        "notice",
        |_| panic!("invalid marker must be ignored")
    ));
}
