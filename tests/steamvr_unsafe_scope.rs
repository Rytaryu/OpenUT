use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn application_unsafe_code_is_confined_to_the_steamvr_and_console_ffi_modules() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let steamvr = src.join("steamvr/ffi.rs");
    let console = src.join("run/stop_windows.rs");
    let desktop = src.join("ui/desktop/console.rs");
    check_source(&src, &[steamvr, console.clone(), desktop.clone()]);

    for path in [console, desktop] {
        let source = fs::read_to_string(&path).expect("read console boundary source");
        let unsafe_blocks = source
            .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .filter(|word| *word == "unsafe")
            .count();
        assert_eq!(
            unsafe_blocks,
            1,
            "{} must use one FFI block",
            path.display()
        );
    }
}

fn check_source(path: &Path, allowed: &[PathBuf]) {
    if path.is_dir() {
        for entry in fs::read_dir(path).expect("read source directory") {
            check_source(&entry.expect("read source entry").path(), allowed);
        }
    } else if !allowed.iter().any(|item| item == path)
        && path.extension().is_some_and(|ext| ext == "rs")
    {
        let source = fs::read_to_string(path).expect("read Rust source");
        assert!(
            !source
                .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .any(|word| matches!(word, "unsafe" | "unsafe_code")),
            "only the SteamVR and console platform boundaries may contain unsafe Rust: {}",
            path.display()
        );
    }
}
