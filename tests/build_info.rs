use std::process::Command;

#[test]
fn version_lists_identity_and_catalogued_features_without_starting_the_runtime() {
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text, openut::build_info::current().version_output());
    let extra_line = openut::build_info::current().kind
        == openut::build_info::BuildKind::Development
        && !openut::build_info::unconfirmed_features().is_empty();
    assert_eq!(text.lines().count(), 4 + usize::from(extra_line));
    assert!(text.starts_with(&openut::build_info::current().environment_header()));
    assert_eq!(
        text.lines().next(),
        Some(format!("OpenUT {}", openut::VERSION).as_str())
    );
}

#[test]
fn version_reports_only_power_as_confirmed_from_the_actual_catalog() {
    use openut_command::Operation;

    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[3], "使える機能 電源の操作");
    assert_eq!(
        openut::build_info::confirmed_features().operations(),
        [Operation::Power]
    );
    assert_eq!(
        openut::build_info::unconfirmed_features(),
        [
            Operation::Tracking,
            Operation::Pairing,
            Operation::Setup,
            Operation::HostWifiQuery,
        ]
    );
    match openut::build_info::current().kind {
        openut::build_info::BuildKind::Release => assert_eq!(lines.len(), 4),
        openut::build_info::BuildKind::Development => {
            assert_eq!(lines.len(), 5);
            assert_eq!(
                lines[4],
                "確かめる前 トラッキング、ペアリング、セットアップ、ホストへの問い合わせ（設定で入れたときだけ）"
            );
        }
    }
}

// Windows launch errors open a synchronous native dialog. Keep the real-binary
// assertion here on other platforms; cli::command_tests and early_error::tests
// cover classification, notification text, and fake exit order on every OS.
#[cfg(not(windows))]
#[test]
fn unknown_arguments_do_not_succeed_as_version_requests() {
    for args in [
        ["--versoin"].as_slice(),
        ["unrecognized-command"].as_slice(),
        ["--version", "extra"].as_slice(),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_openut"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("openut --help")
        );
    }
}

#[test]
fn runtime_environment_cannot_change_the_compiled_identity() {
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("--version")
        .env("GITHUB_SHA", "ffffffffffffffffffffffffffffffffffffffff")
        .env("OPENUT_RELEASE_TAG", "runtime-value-is-not-a-build-tag")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        openut::build_info::current().version_output()
    );
}

#[cfg(unix)]
#[test]
fn non_unicode_unknown_argument_is_an_error() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg(OsString::from_vec(vec![0xff]))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}
