use openut::pose_compare::{self, Options};
use std::ffi::OsString;
use std::process::Command;

fn parse(args: &[&str]) -> Result<Option<Options>, String> {
    pose_compare::parse_args(args.iter().map(OsString::from))
}

#[test]
fn seconds_accepts_only_the_documented_integer_range_and_no_other_arguments() {
    assert_eq!(
        parse(&[]),
        Ok(Some(Options {
            seconds: 20,
            from: None
        }))
    );
    for seconds in ["5", "20", "120"] {
        assert_eq!(
            parse(&["--seconds", seconds]),
            Ok(Some(Options {
                seconds: seconds.parse().unwrap(),
                from: None,
            }))
        );
    }
    for seconds in ["0", "4", "121", "-1", "5.0", "NaN", "inf", "4294967296"] {
        assert_eq!(
            parse(&["--seconds", seconds]),
            Err(pose_compare::SECONDS_ERROR.to_owned())
        );
    }
    assert_eq!(
        parse(&["--seconds"]),
        Err(pose_compare::SECONDS_ERROR.to_owned())
    );
    for args in [
        vec!["--out", "SYNTHETIC-SERIAL-0001"],
        vec!["--seconds", "5", "--seconds", "6"],
        vec!["--help", "extra"],
    ] {
        assert_eq!(parse(&args), Err(pose_compare::USAGE.to_owned()));
    }
    assert_eq!(parse(&["--help"]), Ok(None));
}

#[test]
fn actual_cli_help_includes_comparison_in_default_build() {
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("pose-compare")
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n", pose_compare::USAGE)
    );
}

#[cfg(not(windows))]
#[test]
fn actual_default_cli_rejects_linux_without_creating_capture_files() {
    let path = std::env::temp_dir().join(format!("openut-pose-compare-cli-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["pose-compare", "--seconds", "5"])
        .env("LOCALAPPDATA", &path)
        .env("APPDATA", &path)
        .current_dir(&path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        pose_compare::WINDOWS_ONLY
    );
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
    std::fs::remove_dir(path).unwrap();
}
