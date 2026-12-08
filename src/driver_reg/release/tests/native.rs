use super::*;

#[test]
fn windows_utility_process_has_no_console_attachment() {
    let fixture = Fixture::new();
    let probe = fixture.root.join("console probe.exe");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/console_probe.rs");
    let compiler = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let built = Command::new(compiler)
        .arg("--edition=2024")
        .arg("--crate-name=openut_console_probe")
        .arg(source)
        .arg("-o")
        .arg(&probe)
        .status()
        .expect("compile the standalone console fixture");
    assert!(built.success(), "the console fixture must compile");

    let mut command = Command::new(probe);
    configure_utility_command(&mut command);
    let status = command.status().expect("start the console fixture");
    assert_eq!(
        status.code(),
        Some(0),
        "utility must have no console handle"
    );
}
