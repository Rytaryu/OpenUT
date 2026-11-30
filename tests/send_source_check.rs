use std::fs;
use std::path::Path;

#[test]
fn device_sending_is_confined_to_the_windows_adapter() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let adapter = src.join("dongle_send.rs");
    let mut feature_calls = 0;
    check_rust_files(&src, &adapter, &mut feature_calls);
    assert_eq!(
        feature_calls, 1,
        "expected exactly one HID feature-report call"
    );
}

fn check_rust_files(path: &Path, adapter: &Path, feature_calls: &mut usize) {
    if path.is_dir() {
        for entry in fs::read_dir(path).expect("read source directory") {
            check_rust_files(
                &entry.expect("read source entry").path(),
                adapter,
                feature_calls,
            );
        }
    } else if path.extension().is_some_and(|ext| ext == "rs") {
        let source: String = fs::read_to_string(path)
            .expect("read Rust source")
            .split_whitespace()
            .collect();
        for prohibited in [
            "send_output_report",
            "get_feature_report",
            "HidD_SetFeature",
            "HidD_GetFeature",
            "HidD_SetOutputReport",
            "WriteFile",
        ] {
            assert!(!source.contains(prohibited), "{path:?} names {prohibited}");
        }
        if path == adapter {
            assert!(
                !source.contains(".write("),
                "HID input/output write is not used"
            );
            *feature_calls += source.matches(".send_feature_report(").count();
        } else {
            for hid_api in ["hidapi", "HidApi", "HidDevice", "send_feature_report"] {
                assert!(!source.contains(hid_api), "{path:?} names {hid_api}");
            }
        }
    }
}
