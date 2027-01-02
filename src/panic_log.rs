//! Best-effort panic diagnostics in a local-only application log.

use openut::paths::AppPaths;
use openut_core::time::{LogTime, UtcOffset};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::panic::{self, PanicHookInfo};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn install() {
    let Some(root) = AppPaths::resolve(None, None).app_log_dir else {
        return;
    };
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // Do not reuse a logger or lock that the panicking thread might hold.
        let _ = append(&root, info);
        previous(info);
    }));
}

fn append(root: &Path, info: &PanicHookInfo<'_>) -> io::Result<()> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis());
    let now = LogTime(i64::try_from(millis).unwrap_or(i64::MAX));
    let (date, _) = now.to_local(UtcOffset(0));
    // Panic messages are arbitrary text. Report bundles only recognize
    // ordinary openut-YYYYMMDD.log files, so never put them there.
    let name = format!(
        "openut-panic-{:04}{:02}{:02}.log",
        date.year, date.month, date.day
    );
    fs::create_dir_all(root)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(name))?;

    let place = info.location().map_or_else(
        || "場所不明".to_owned(),
        |loc| {
            // Dependency source locations can include the build machine's path.
            let name = loc.file().rsplit(['/', '\\']).next().unwrap_or_default();
            format!("{name}:{}:{}", loc.line(), loc.column())
        },
    );
    let message = info.payload_as_str().unwrap_or("文字列ではないパニック");
    let message = message.replace('\r', "\\r").replace('\n', "\\n");
    let record = format!("{now} UTC パニック（{place}）: {message}\n");
    file.write_all(record.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::{self, Command, Output};

    const CHILD: &str = "OPENUT_PANIC_LOG_TEST_CHILD";
    const MESSAGE: &str = "synthetic fault message\nsecond line";

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run_child(local_data: &Path) -> Output {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "panic_log::tests::panic_hook_appends_and_preserves_the_original_failure",
                "--nocapture",
            ])
            .env("LOCALAPPDATA", local_data)
            .env(CHILD, "1")
            .env("RUST_BACKTRACE", "0")
            .output()
            .unwrap()
    }

    #[test]
    fn panic_hook_appends_and_preserves_the_original_failure() {
        let panic_line = line!() + 3;
        if std::env::var_os(CHILD).is_some() {
            install();
            panic!("{MESSAGE}");
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = TempDir(
            std::env::temp_dir().join(format!("openut-panic-log-{}-{nonce}", process::id())),
        );
        fs::create_dir(&root.0).unwrap();

        let working = root.0.join("working");
        let failed = run_child(&working);
        assert_eq!(failed.status.code(), Some(101));
        assert!(String::from_utf8_lossy(&failed.stderr).contains(MESSAGE));
        let logs = working.join("OpenUT/logs");
        let mut entries = fs::read_dir(logs).unwrap();
        let log = entries.next().unwrap().unwrap().path();
        assert!(entries.next().is_none());
        let filename = log.file_name().unwrap().to_str().unwrap();
        let day = filename.strip_prefix("openut-panic-").unwrap();
        assert!(openut::report::parse_log_name(&format!("openut-{day}")).is_some());
        assert!(openut::report::parse_log_name(filename).is_none());
        let record = fs::read_to_string(log).unwrap();
        assert!(record.contains(&format!(" UTC パニック（panic_log.rs:{panic_line}:")));
        assert!(record.ends_with("synthetic fault message\\nsecond line\n"));
        assert_eq!(record.lines().count(), 1);

        // A regular file in place of the log directory must not cause a second panic.
        let blocked = root.0.join("blocked");
        fs::create_dir_all(blocked.join("OpenUT")).unwrap();
        fs::write(blocked.join("OpenUT/logs"), "unchanged").unwrap();
        let failed = run_child(&blocked);
        assert_eq!(failed.status.code(), Some(101));
        assert!(String::from_utf8_lossy(&failed.stderr).contains(MESSAGE));
        assert_eq!(
            fs::read_to_string(blocked.join("OpenUT/logs")).unwrap(),
            "unchanged"
        );
    }
}
