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
fn command_preserves_argument_boundaries_and_adds_only_the_restart_marker() {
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
        vec![(
            std::ffi::OsStr::new(RESTARTED_ENV),
            Some(std::ffi::OsStr::new("1"))
        )]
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
    assert_eq!(host.active, None);
    assert_eq!(
        *host.events.borrow(),
        vec![
            "closed",
            "log_and_close_log",
            "spawn",
            "wait",
            "log_and_close_log",
            "spawn",
            "wait",
            "log_and_close_log",
            "spawn",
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
        vec!["closed", "spawn", "wait", "wait"]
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
