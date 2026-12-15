use std::process::Command;

#[test]
fn help_documents_default_methods_and_the_command_is_listed_globally() {
    let help = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["calib-compare", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    for text in [
        "openut calib-compare DIRECTORY",
        "--methods",
        "scale1",
        "static-none",
        "accel-none",
        "hist-2",
        "hist-3",
        "hist-5",
        "--history-clear-before",
        "--min-scale",
        "--max-scale",
    ] {
        assert!(help.contains(text), "{text}");
    }
    let global = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(global.status.success());
    assert!(
        String::from_utf8(global.stdout)
            .unwrap()
            .contains("openut calib-compare DIRECTORY")
    );
}

#[test]
fn directory_error_redacts_the_private_path() {
    let private_path = std::env::temp_dir().join(format!(
        "SYNTHETIC-PRIVATE-PARENT-{}/missing-directory",
        std::process::id()
    ));
    let result = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-compare")
        .arg(&private_path)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let text = String::from_utf8(result.stderr).unwrap();
    assert!(text.contains("比較するフォルダーを読み込めませんでした"));
    assert!(!text.contains("SYNTHETIC-PRIVATE-PARENT"));
    assert!(!text.contains(&private_path.to_string_lossy().to_string()));
}

#[test]
fn missing_history_clear_point_is_rejected_without_echoing_the_private_path() {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/calib-synthetic");
    let result = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("calib-compare")
        .arg(directory)
        .args([
            "--methods",
            "hist-3",
            "--history-clear-before",
            "SYNTHETIC-PRIVATE-PARENT/missing.json",
        ])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let text = String::from_utf8(result.stderr).unwrap();
    assert!(!text.contains("SYNTHETIC-PRIVATE-PARENT"));
    assert!(text.contains("比較するフォルダーを読み込めませんでした"));
}
