use super::*;
use crate::steamvr_settings::{HubDriver, HubToggle};

fn fixture() -> Fixture {
    let mut fixture = Fixture::new();
    fixture.runtime = fixture.root.join("利用者/SteamVRソフト");
    fixture.current = fixture.root.join("利用者/日本語/OpenUT/openut");
    fixture.other = fixture.root.join("利用者/Hub/vive_ultimate_tracker");
    fs::create_dir_all(fixture.runtime.join("bin/win64")).unwrap();
    fs::write(fixture.runtime.join("bin/win64/vrpathreg.exe"), []).unwrap();
    for (path, name) in [
        (&fixture.current, "openut"),
        (&fixture.other, "vive_ultimate_tracker"),
    ] {
        fs::create_dir_all(path).unwrap();
        fs::write(
            path.join("driver.vrdrivermanifest"),
            serde_json::json!({"name":name}).to_string(),
        )
        .unwrap();
    }
    fixture
}

fn replay(encode: impl Fn(&str) -> Vec<u8>) {
    let fixture = fixture();
    let config = fixture.root.join("利用者/設定");
    fs::create_dir_all(&config).unwrap();
    let settings = config.join("steamvr.vrsettings");
    fs::write(
        &settings,
        r#"{"driver_vive_ultimate_tracker":{"enable":true},"other":7}"#,
    )
    .unwrap();
    let value = serde_json::json!({
        "runtime": [fixture.runtime], "config": [config],
        "external_drivers": [fixture.other], "preserved": "other registration metadata",
    });
    fs::write(&fixture.registry, encode(&value.to_string())).unwrap();
    let before = fs::read(&fixture.registry).unwrap();
    assert_eq!(
        find_vrpathreg(&fixture.registry).unwrap(),
        fixture.runtime.join("bin/win64/vrpathreg.exe")
    );
    assert_eq!(
        fs::read(&fixture.registry).unwrap(),
        before,
        "reading never rewrites the registry"
    );
    let apply = |action, path: &Path| {
        let mut value = crate::vrpaths::read(&fixture.registry).unwrap();
        let paths = value["external_drivers"].as_array_mut().unwrap();
        paths.retain(|entry| !same_path(entry.as_str().unwrap(), path.to_str().unwrap()).unwrap());
        if action == DriverAction::Register {
            paths.push(serde_json::Value::String(path.to_str().unwrap().to_owned()));
        }
        fs::write(&fixture.registry, encode(&value.to_string())).unwrap();
        Ok(())
    };
    let registration = fixture.registration();
    assert!(
        registration
            .inspect(HubDriverState::Enabled, true)
            .registration
            .add
    );
    let mut calls = 0;
    let mut log = String::new();
    let added = registration
        .register_using(
            |_, action, path| {
                calls += 1;
                assert_eq!(action, DriverAction::Register);
                apply(action, path)
            },
            |line| log = line.to_owned(),
        )
        .unwrap();
    assert_eq!(calls, 1);
    assert!(added.changed);
    let after_add = fs::read(&fixture.registry).unwrap();
    let restarted = fixture.registration();
    assert!(
        !restarted
            .inspect(HubDriverState::Enabled, true)
            .registration
            .add
    );
    assert!(
        !restarted
            .register_using(|_, _, _| panic!("do not register twice"), |_| {})
            .unwrap()
            .changed
    );
    assert_eq!(fs::read(&fixture.registry).unwrap(), after_add);
    let hub = HubDriver::new(&fixture.root, &fixture.current.with_file_name("OpenUT.exe"));
    assert_eq!(hub.state(), Ok(HubDriverState::Enabled));
    hub.toggle(HubToggle::Off, || Ok(false), |_| {}).unwrap();
    assert_eq!(hub.state(), Ok(HubDriverState::Disabled));
    assert_eq!(fs::read(&fixture.registry).unwrap(), after_add);
    let settings_value: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(settings_value["other"], 7);
    hub.toggle(HubToggle::On, || Ok(false), |_| {}).unwrap();
    assert_eq!(hub.state(), Ok(HubDriverState::Enabled));
    registration
        .unregister_with(|_, action, path| apply(action, path), same_path, |_| {})
        .unwrap();
    let only_other = crate::vrpaths::read(&fixture.registry).unwrap();
    assert_eq!(
        only_other["external_drivers"],
        serde_json::json!([fixture.other])
    );
    registration
        .register_using(|_, action, path| apply(action, path), |_| {})
        .unwrap();
    registration
        .uninstall_using(|_, action, path| apply(action, path), |_| {})
        .unwrap();
    let only_other = crate::vrpaths::read(&fixture.registry).unwrap();
    assert_eq!(
        only_other["external_drivers"],
        serde_json::json!([fixture.other])
    );
    assert_eq!(only_other["preserved"], "other registration metadata");
    for path in [&fixture.root, &fixture.current, &fixture.other] {
        assert!(!log.contains(path.to_str().unwrap()));
    }
}

#[test]
fn unicode_utf8_registration_restart_hub_and_uninstall_replay() {
    for bom in [false, true] {
        replay(|text| {
            let mut bytes = if bom { vec![0xef, 0xbb, 0xbf] } else { vec![] };
            bytes.extend(text.as_bytes());
            bytes
        });
    }
}

#[cfg(windows)]
#[test]
fn cp932_registration_restart_hub_and_uninstall_replay() {
    crate::vrpaths::with_code_page(932, || {
        replay(|text| crate::vrpaths::fixture_bytes(text, 932))
    });
}

#[test]
fn undecodable_registry_stops_commands_without_modifying_it_or_logging_paths() {
    // A lone CP932 lead byte is valid in some SBCS code pages (for example,
    // 0x83 is U+0192 in Windows-1252). Pin this malformed-CP932 fixture only on
    // the test thread instead of depending on the Windows runner's ACP.
    #[cfg(windows)]
    crate::vrpaths::with_code_page(932, undecodable_registry_replay);
    #[cfg(not(windows))]
    undecodable_registry_replay();
}

fn undecodable_registry_replay() {
    let fixture = fixture();
    let bytes = [
        br#"{"runtime":[""#.as_slice(),
        &[0x83],
        br#""],"external_drivers":[]}"#,
    ]
    .concat();
    fs::write(&fixture.registry, &bytes).unwrap();
    let mut log = String::new();
    let error = fixture
        .registration()
        .register_using(
            |_, _, _| panic!("no command for invalid registry"),
            |line| log = line.to_owned(),
        )
        .unwrap_err();
    assert_eq!(error.failure, Failure::RegistryEncoding);
    assert_eq!(fs::read(&fixture.registry).unwrap(), bytes);
    assert!(!log.contains(fixture.root.to_str().unwrap()));
    assert!(log.contains("文字コード"));
}
