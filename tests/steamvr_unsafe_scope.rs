use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn application_unsafe_code_is_confined_to_platform_ffi_modules() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let steamvr = src.join("steamvr/ffi.rs");
    let console = src.join("run/stop_windows.rs");
    let desktop = src.join("ui/desktop/console.rs");
    let motion = src.join("ui/desktop/windows_motion.rs");
    let audio = src.join("ui/setup/audio/wave_out.rs");
    let foreground = src.join("restart/foreground/windows.rs");
    let path_compare = src.join("windows_path/ordinal_windows.rs");
    let app_id = src.join("app_id_windows.rs");
    let single_instance = src.join("single_instance/windows.rs");
    check_source(
        &src,
        &[
            steamvr,
            console.clone(),
            desktop.clone(),
            motion.clone(),
            audio,
            foreground,
            path_compare.clone(),
            app_id.clone(),
            single_instance,
        ],
    );

    for path in [console, desktop, motion, path_compare, app_id] {
        let source = fs::read_to_string(&path).expect("read platform boundary source");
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
            "only the platform FFI boundaries may contain unsafe Rust: {}",
            path.display()
        );
    }
}
