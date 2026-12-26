//! `openut installer verify`, which `release.yml` runs on a freshly built installer.
//! The checks themselves are tested in `src/update/provenance/tests.rs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BUNDLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/update/provenance/testdata/v0.1.6.sigstore.json"
);

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "openut-installer-verify-{}-{name}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify(installer: &Path, bundle: &Path, version: &str) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .args(["installer", "verify"])
        .args([installer, bundle])
        .arg(version)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    (
        output.status.code(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
fn rejected_files_report_one_line_with_the_kind_and_its_exit_code() {
    let directory = TestDirectory::new("rejected");
    let installer = directory.0.join("setup.exe");
    fs::write(&installer, b"not the published installer").unwrap();
    // build.yml makes the same check with a real installer on Windows.
    assert_eq!(
        verify(&installer, Path::new(BUNDLE), "0.1.6"),
        (
            Some(30),
            "来歴の証明を確認できませんでした　ファイルが違う\n".to_owned()
        )
    );
    assert_eq!(
        verify(&installer, Path::new(BUNDLE), "0.1.5"),
        (
            Some(30),
            "来歴の証明を確認できませんでした　作成元が違う\n".to_owned()
        )
    );
    let oversized = directory.0.join("oversized.sigstore.json");
    fs::write(&oversized, vec![b' '; 1024 * 1024]).unwrap();
    assert_eq!(
        verify(&installer, &oversized, "0.1.6"),
        (
            Some(30),
            "来歴の証明を確認できませんでした　証明を読めない\n".to_owned()
        )
    );
}

#[test]
fn files_that_cannot_be_read_have_their_own_exit_code() {
    let directory = TestDirectory::new("missing");
    let installer = directory.0.join("setup.exe");
    fs::write(&installer, b"not the published installer").unwrap();
    let missing = directory.0.join("missing");
    let expected = (
        Some(32),
        "来歴の証明を確認できませんでした　ファイルを読めない\n".to_owned(),
    );
    assert_eq!(verify(&missing, Path::new(BUNDLE), "0.1.6"), expected);
    assert_eq!(verify(&installer, &missing, "0.1.6"), expected);
}

#[test]
fn the_usage_does_not_mention_the_installer_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_openut"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let usage = String::from_utf8(output.stdout).unwrap();
    assert!(usage.contains("openut --version"));
    assert!(!usage.contains("installer"));
}
