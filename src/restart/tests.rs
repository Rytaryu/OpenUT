use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use openut_runtime::exit::RESTART_EXIT;

fn launch() -> Launch {
    Launch::from_parts(
        PathBuf::from("synthetic application/openut.exe"),
        [
            "run",
            "--record",
            "synthetic capture",
            "--try",
            "MVP",
            "--config",
            "synthetic.toml",
        ]
        .map(OsString::from)
        .to_vec(),
        PathBuf::from("synthetic working directory"),
    )
}

#[test]
fn capture_keeps_the_original_executable_arguments_and_directory() {
    let launch = Launch::capture().unwrap();
    assert_eq!(launch.executable(), std::env::current_exe().unwrap());
    assert_eq!(
        launch.arguments(),
        std::env::args_os().skip(1).collect::<Vec<_>>()
    );
    assert_eq!(launch.directory(), std::env::current_dir().unwrap());
}

#[test]
fn command_preserves_argument_boundaries_and_removes_the_update_marker() {
    let launch = launch();
    let command = launch.command();
    assert_eq!(command.get_program(), launch.executable().as_os_str());
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        launch
            .arguments()
            .iter()
            .map(OsString::as_os_str)
            .collect::<Vec<_>>()
    );
    assert_eq!(command.get_current_dir(), Some(launch.directory()));
    assert_eq!(
        command.get_envs().collect::<Vec<_>>(),
        vec![
            (
                std::ffi::OsStr::new(RESTARTED_ENV),
                Some(std::ffi::OsStr::new("1"))
            ),
            (std::ffi::OsStr::new(update::UPDATED_FROM_ENV), None)
        ]
    );
}

#[cfg(unix)]
#[test]
fn command_does_not_lossily_convert_non_unicode_arguments() {
    use std::os::unix::ffi::OsStringExt;
    let argument = OsString::from_vec(vec![b's', 0xff, b'x']);
    let launch = Launch::from_parts(
        "synthetic-openut".into(),
        vec![argument.clone()],
        "synthetic-directory".into(),
    );
    assert_eq!(
        launch.command().get_args().collect::<Vec<_>>(),
        vec![argument.as_os_str()]
    );
}

struct FakeHost {
    waits: VecDeque<io::Result<i32>>,
    spawn_error: Option<io::Error>,
    attempts: usize,
    generations: Vec<u64>,
    active: Option<usize>,
    launches: Vec<(PathBuf, Vec<OsString>, PathBuf)>,
    events: Rc<RefCell<Vec<&'static str>>>,
}

impl FakeHost {
    fn new(waits: impl IntoIterator<Item = io::Result<i32>>) -> Self {
        Self {
            waits: waits.into_iter().collect(),
            spawn_error: None,
            attempts: 0,
            generations: Vec::new(),
            active: None,
            launches: Vec::new(),
            events: Rc::new(RefCell::new(vec!["closed"])),
        }
    }
}

impl ProcessHost for FakeHost {
    type Child = usize;

    fn spawn(&mut self, launch: &Launch) -> io::Result<usize> {
        assert!(self.active.is_none(), "a second child overlapped the first");
        self.events.borrow_mut().push("spawn");
        self.attempts += 1;
        self.generations.push(launch.generation());
        if let Some(error) = self.spawn_error.take() {
            return Err(error);
        }
        self.launches.push((
            launch.executable().to_owned(),
            launch.arguments().to_vec(),
            launch.directory().to_owned(),
        ));
        self.active = Some(self.attempts);
        Ok(self.attempts)
    }

    fn wait(&mut self, child: &mut usize) -> io::Result<i32> {
        assert_eq!(self.active, Some(*child));
        self.events.borrow_mut().push("wait");
        let result = self
            .waits
            .pop_front()
            .expect("test supplied a child result");
        if !result
            .as_ref()
            .is_err_and(|e| e.kind() == io::ErrorKind::Interrupted)
        {
            self.active = None;
        }
        result
    }

    fn allow_foreground(&mut self, child: &usize) {
        assert_eq!(self.active, Some(*child));
        self.events.borrow_mut().push("foreground");
    }
}

#[test]
fn a_restarted_child_exits_with_the_marker_without_launching_another_process() {
    let mut host = FakeHost::new([]);
    let mut lines = 0;
    assert_eq!(
        after_close_with(&launch(), true, &mut host, || lines += 1),
        Ok(RESTART_EXIT)
    );
    assert_eq!(host.attempts, 0);
    assert_eq!(lines, 0);
    assert_eq!(*host.events.borrow(), vec!["closed"]);
}

#[test]
fn the_original_parent_waits_before_every_next_spawn_and_preserves_the_exit_code() {
    let launch = launch();
    let mut host = FakeHost::new([Ok(RESTART_EXIT), Ok(RESTART_EXIT), Ok(37)]);
    let events = Rc::clone(&host.events);
    let result = after_close_with(&launch, false, &mut host, || {
        events.borrow_mut().push("log_and_close_log");
    });
    assert_eq!(result, Ok(37));
    assert_eq!(host.attempts, 3);
    assert_eq!(host.generations, vec![1, 2, 3]);
    assert_eq!(host.active, None);
    assert_eq!(
        *host.events.borrow(),
        vec![
            "closed",
            "log_and_close_log",
            "spawn",
            "foreground",
            "wait",
            "log_and_close_log",
            "spawn",
            "foreground",
            "wait",
            "log_and_close_log",
            "spawn",
            "foreground",
            "wait",
        ]
    );
    assert!(host.launches.iter().all(|(exe, args, cwd)| {
        exe == launch.executable() && args == launch.arguments() && cwd == launch.directory()
    }));
}

#[test]
fn an_interrupted_wait_does_not_launch_another_child_or_return_early() {
    let mut host = FakeHost::new([Err(io::Error::from(io::ErrorKind::Interrupted)), Ok(0)]);
    assert_eq!(after_close_with(&launch(), false, &mut host, || {}), Ok(0));
    assert_eq!(host.attempts, 1);
    assert_eq!(
        *host.events.borrow(),
        vec!["closed", "spawn", "foreground", "wait", "wait"]
    );
}

#[test]
fn spawn_and_wait_errors_do_not_trigger_an_automatic_restart() {
    for kind in [
        io::ErrorKind::NotFound,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::Other,
    ] {
        let mut host = FakeHost::new([]);
        host.spawn_error = Some(io::Error::new(kind, "synthetic private path"));
        let failure = after_close_with(&launch(), false, &mut host, || {}).unwrap_err();
        assert_eq!(failure, Failure::Spawn { kind, code: None });
        assert_eq!(host.attempts, 1);
        assert!(!failure.message().contains("synthetic private path"));
    }
    let mut host = FakeHost::new([Err(io::Error::other("synthetic detail"))]);
    let failure = after_close_with(&launch(), false, &mut host, || {}).unwrap_err();
    assert_eq!(
        failure,
        Failure::Wait {
            kind: io::ErrorKind::Other,
            code: None
        }
    );
    assert_eq!(host.attempts, 1);
    assert!(!failure.message().contains("synthetic detail"));
}

#[test]
fn restart_failures_use_the_approved_lines_and_notify_exactly_once() {
    for (failure, message) in [
        (
            Failure::CloseTimedOut,
            "OpenUTを再起動できませんでした\nドングルとの接続を閉じられませんでした\nOpenUTをもう一度起動してください",
        ),
        (
            Failure::Spawn {
                kind: io::ErrorKind::NotFound,
                code: Some(2),
            },
            "OpenUTを再起動できませんでした\nOpenUTの実行ファイルが見つかりません\nOpenUTをもう一度起動してください",
        ),
        (
            Failure::Spawn {
                kind: io::ErrorKind::PermissionDenied,
                code: Some(5),
            },
            "OpenUTを再起動できませんでした\nOpenUTの実行ファイルへのアクセスが拒否されました\nOpenUTをもう一度起動してください",
        ),
        (
            Failure::Spawn {
                kind: io::ErrorKind::Other,
                code: Some(1234),
            },
            "OpenUTを再起動できませんでした\nエラーコード 1234\nOpenUTをもう一度起動してください",
        ),
        (
            Failure::Spawn {
                kind: io::ErrorKind::Other,
                code: None,
            },
            "OpenUTを再起動できませんでした\nOpenUTをもう一度起動してください",
        ),
    ] {
        let mut notices = Vec::new();
        failure.notify_with(|text| notices.push(text.to_owned()));
        assert_eq!(notices, vec![message]);
    }
}

#[test]
fn an_early_failure_is_reported_only_by_the_restarted_child_with_the_console_line() {
    let line = "VIVE Hubのサーバーが動いています。";
    for restarted in [false, true] {
        let mut notices = Vec::new();
        notify_early_error_with(restarted, line, |text| notices.push(text.to_owned()));
        if restarted {
            assert_eq!(
                notices,
                vec![format!("OpenUTを再起動できませんでした\n{line}")]
            );
        } else {
            assert!(notices.is_empty());
        }
    }
}

#[test]
fn generation_marker_rejects_empty_zero_non_numbers_and_overflow() {
    use std::ffi::OsStr;
    assert_eq!(parse_generation(None), None);
    for value in [
        "",
        "0",
        "-1",
        "+1",
        "1.0",
        " 1",
        "no",
        "18446744073709551616",
    ] {
        assert_eq!(parse_generation(Some(OsStr::new(value))), None);
    }
    assert_eq!(parse_generation(Some(OsStr::new("1"))), Some(1));
    assert_eq!(parse_generation(Some(OsStr::new("2"))), Some(2));
}

#[test]
fn repeated_restarts_consume_the_active_childs_generation_without_parent_rewrites() {
    use crate::run::handoff::{Candidates, Observation, Prepared};
    use crate::tracker_names::{TrackerNames, TrackerSerial};
    use openut_core::time::LogDate;
    use openut_core::tracker::Serial;
    use openut_dongle::decode::TrackerAddress;
    use openut_runtime::Slot;

    fn address(slot: u8) -> TrackerAddress {
        TrackerAddress::from_identifier([0xfb, 0xfc, 0xfd, 0xfe, slot])
    }
    fn make(names: &TrackerNames, slots: &[u8], host: u8) -> Prepared {
        Prepared::collect(
            0,
            names,
            slots.iter().map(|&slot| Observation {
                slot: Slot::new(slot).unwrap(),
                last_report_ms: Some(0),
                departed: false,
                serial: Some(Serial(format!("RESTART-SYNTHETIC-{slot}"))),
                address: Some(address(slot)),
                firmware: Some("1.2.3".into()),
                host: slot == host,
                wifi_connected: slot != host,
            }),
        )
    }
    struct MemoryHost {
        bytes: Option<Vec<u8>>,
        names: TrackerNames,
        generations: Vec<u64>,
        observed: Vec<Vec<(u8, bool)>>,
        fail_write: bool,
        leave_old_file: bool,
        change_rows: bool,
    }
    impl ProcessHost for MemoryHost {
        type Child = usize;
        fn spawn(&mut self, launch: &Launch) -> io::Result<usize> {
            self.generations.push(launch.generation());
            let bytes = if self.leave_old_file {
                self.bytes.clone()
            } else {
                self.bytes.take()
            };
            let mut rows = Vec::new();
            if let Some(bytes) = bytes
                && let Ok(mut candidates) =
                    Candidates::read(&bytes, 101_500, Some(launch.generation()), &self.names)
            {
                candidates.start(0);
                for number in 0..5 {
                    if let Some(identity) =
                        candidates.take(800, Slot::new(number).unwrap(), Some(address(number)))
                    {
                        rows.push((number, identity.host));
                    }
                }
            }
            self.observed.push(rows);
            Ok(self.generations.len())
        }
        fn wait(&mut self, child: &mut usize) -> io::Result<i32> {
            if *child != 1 {
                return Ok(0);
            }
            // The running child writes its own current state after closing. The
            // waiting parent has no access to this write operation.
            if self.fail_write {
                if !self.leave_old_file {
                    self.bytes = None;
                }
            } else {
                let slots: &[u8] = if self.change_rows {
                    &[2, 3]
                } else {
                    &[0, 1, 2]
                };
                self.bytes = Some(
                    make(&self.names, slots, if self.change_rows { 2 } else { 1 })
                        .encode(101_000, 2)
                        .unwrap(),
                );
            }
            Ok(RESTART_EXIT)
        }
    }

    for (fail_write, leave_old_file, change_rows) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (true, true, false),
    ] {
        let mut names = TrackerNames::default();
        for slot in 0..4 {
            names.observe_serial(
                address(slot),
                &TrackerSerial::new(&format!("RESTART-SYNTHETIC-{slot}")).unwrap(),
                LogDate::from_days_since_epoch(20_000).unwrap(),
                |_| Ok(()),
            );
        }
        let initial = make(&names, &[0, 1, 2], 1).encode(100_000, 1).unwrap();
        let mut parent_writes = 0;
        let bytes = {
            parent_writes += 1;
            Some(initial)
        };
        let mut host = MemoryHost {
            bytes,
            names,
            generations: Vec::new(),
            observed: Vec::new(),
            fail_write,
            leave_old_file,
            change_rows,
        };
        let mut restart_lines = 0;
        assert_eq!(
            after_close_with(&launch(), false, &mut host, || restart_lines += 1),
            Ok(0)
        );
        assert_eq!(parent_writes, 1);
        assert_eq!(restart_lines, 2);
        assert_eq!(host.generations, vec![1, 2]);
        assert_eq!(host.observed[0], vec![(0, false), (1, true), (2, false)]);
        let expected = if fail_write {
            Vec::new()
        } else if change_rows {
            vec![(2, true), (3, false)]
        } else {
            vec![(0, false), (1, true), (2, false)]
        };
        assert_eq!(host.observed[1], expected);
    }
}

#[test]
fn a_normal_no_argument_launch_is_restarted_without_adding_arguments() {
    let launch = Launch::from_parts(
        "synthetic OpenUT.exe".into(),
        Vec::new(),
        "synthetic directory".into(),
    );
    let command = launch.command();
    assert!(command.get_args().next().is_none());
    assert_eq!(command.get_current_dir(), Some(launch.directory()));
    assert_eq!(command.get_program(), launch.executable().as_os_str());
}
