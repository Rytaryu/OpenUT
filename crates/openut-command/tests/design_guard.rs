use std::collections::BTreeSet;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::Command;

use openut_command::{
    COMMANDS, CommandId, Confidence, Operation, Risk, SetupIntent, TrackerAddress,
    setup_report_builder, tracker_builder,
};

const PROTOCOL_DESIGN: &str = include_str!("../../../docs/design/commands.md");
const CRATE_ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn documented_risk(risk: &str) -> Risk {
    let risk = risk.trim_start_matches('*');
    if risk.starts_with("中身による") {
        Risk::DependsOnPayload
    } else if risk.starts_with("禁止・壊す") {
        Risk::ProhibitedDamage
    } else if risk.starts_with("禁止・再起動") {
        Risk::ProhibitedRestart
    } else if risk.starts_with("禁止・消す") || risk.starts_with("禁止・書く") {
        Risk::ProhibitedEraseOrWrite
    } else if risk.starts_with("利用者の操作のときだけ") {
        Risk::UserActionOnly
    } else if risk.starts_with("問い合わせ") {
        Risk::Query
    } else if risk.starts_with("状態を変える") {
        if risk.contains("読み出しは問い合わせ") {
            Risk::StateChangingAndQuery
        } else if risk.contains("書き込みの恐れ") {
            Risk::StateChangingWithPossibleWrite
        } else {
            Risk::StateChanging
        }
    } else if risk.starts_with("不明") {
        if risk.contains("禁止・再起動") {
            Risk::UnknownWithProhibitedRestart
        } else {
            Risk::Unknown
        }
    } else {
        panic!("unrecognized risk in the command design");
    }
}

fn documented_confidence(meaning: &str, confidence: &str) -> Confidence {
    let partially_unknown = confidence.contains("未確認") || meaning.contains("未確認");
    match confidence {
        "未確認" => Confidence::Unverified,
        known if known.starts_with("解析（実機）") && partially_unknown => {
            Confidence::PartialDeviceAnalysis
        }
        known if known.starts_with("解析（実機）") => Confidence::DeviceAnalysis,
        known if known.starts_with("解析") && partially_unknown => Confidence::PartialAnalysis,
        known if known.starts_with("解析") => Confidence::Analysis,
        _ => panic!("unrecognized confidence in the command design"),
    }
}

#[test]
fn command_catalog_matches_the_protocol_design() {
    let mut documented = BTreeSet::new();
    for line in PROTOCOL_DESIGN
        .lines()
        .skip_while(|line| !line.starts_with("## 3. "))
        .take_while(|line| !line.starts_with("## 6. "))
    {
        let Some(row) = line.strip_prefix("| ") else {
            continue;
        };
        let fields: Vec<_> = row.split('|').map(str::trim).collect();
        let &[id, _, meaning, _, confidence, risk, ..] = fields.as_slice() else {
            continue;
        };
        if !["DC-", "TC-", "UC-"]
            .into_iter()
            .any(|family| id.starts_with(family))
        {
            continue;
        }
        assert!(documented.insert(id), "design lists {id} more than once");
        let spec = COMMANDS
            .iter()
            .find(|spec| spec.id.as_str() == id)
            .unwrap_or_else(|| panic!("{id} is missing from the catalog"));
        assert_eq!(spec, spec.id.spec(), "{id}");
        assert_eq!(spec.risk, documented_risk(risk), "{id}");
        assert_eq!(
            spec.confidence,
            documented_confidence(meaning, confidence),
            "{id}",
        );
        assert_eq!(
            spec.owner_confirmation.is_some(),
            confidence.contains("オーナーが確かめた"),
            "{id}",
        );
        if let Some(owner) = spec.owner_confirmation {
            assert!(spec.risk.can_be_confirmed(), "{id}");
            assert!(confidence.contains(owner.date), "{id}: owner date differs");
            assert!(
                confidence.contains(&format!("#{}", owner.issue_or_pr)),
                "{id}: owner issue or PR differs",
            );
        }
    }
    let catalog: BTreeSet<_> = COMMANDS.iter().map(|spec| spec.id.as_str()).collect();
    assert_eq!(COMMANDS.len(), catalog.len(), "duplicate catalog ID");
    assert_eq!(catalog, documented);
}

#[test]
fn prohibited_commands_never_have_tracker_builders() {
    for spec in COMMANDS {
        if let Some(builder) = tracker_builder(spec.id) {
            assert_eq!(builder.id(), spec.id);
            assert!(!spec.risk.is_prohibited(), "{}", spec.id);
        }
        if spec.owner_confirmation.is_some() {
            assert!(spec.risk.can_be_confirmed(), "{}", spec.id);
        }
    }
    assert!(openut_command::setup_report_builder().is_some());
}

#[test]
fn reviewed_protocol_commands_keep_their_meanings_partially_unverified() {
    for id in [CommandId::Tc08, CommandId::Tc09, CommandId::Tc14] {
        let spec = id.spec();
        assert_eq!(spec.risk, Risk::StateChanging, "{id}");
        assert_eq!(spec.confidence, Confidence::PartialDeviceAnalysis, "{id}");
        assert!(spec.risk.can_be_confirmed(), "{id}");
        assert!(!spec.risk.is_prohibited(), "{id}");
    }
}

#[test]
fn map_setup_fw2_matches_the_reviewed_fixed_wire_report() {
    // The address is synthetic. Neither the setup intent nor its builder accepts
    // a FW stage number or arbitrary command text.
    let target = TrackerAddress::from_bytes([0x77, 0x01, 0x02, 0x03, 0x04]);
    let builder = setup_report_builder().expect("the documented setup builder is available");
    let reports =
        builder(SetupIntent::Fw2, target, *b"FR").expect("build the fixed FW2 setup report");
    assert_eq!(SetupIntent::Fw2.id(), CommandId::Tc09);
    assert_eq!(reports.len(), 1);
    let mut expected = [0; 64];
    expected[..15].copy_from_slice(&[
        0x18, 15, 0x03, 0x23, 0x77, 0x01, 0x02, 0x03, 0x04, 0, 1, 3, b'F', b'W', b'2',
    ]);
    assert_eq!(reports[0].as_bytes_for_transport(), &expected);
}

#[test]
fn feature_commands_match_the_protocol_design() {
    let section = PROTOCOL_DESIGN
        .split_once("### 8.3 ")
        .expect("the command design has a feature table")
        .1
        .split_once("### 8.4 ")
        .expect("the command design has the next section")
        .0;
    for operation in Operation::ALL {
        let row = section
            .lines()
            .find(|line| line.starts_with(&format!("| {} |", operation.label())))
            .expect("every operation has a documented row");
        let documented: BTreeSet<_> = row
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
            .filter(|token| token.starts_with("TC-") || token.starts_with("DC-"))
            // DC-01 names the carrier, not an independently sent scoped command.
            .filter(|token| *token != "DC-01")
            .collect();
        let actual: BTreeSet<_> = operation.commands().iter().map(|id| id.as_str()).collect();
        assert_eq!(actual, documented, "{}", operation.label());
    }
}

#[test]
fn host_wifi_query_is_a_separate_unconfirmed_feature_in_both_design_tables() {
    let operation = Operation::HostWifiQuery;
    // Read the release design at runtime: its migration section quotes an
    // obsolete executable marker that must not be linked into this test binary.
    let release_design =
        fs::read_to_string(Path::new(CRATE_ROOT).join("../../docs/design/release.md"))
            .expect("read release feature design");
    for document in [PROTOCOL_DESIGN, &release_design] {
        let row = document
            .lines()
            .find(|line| line.starts_with(&format!("| {} |", operation.label())))
            .expect("the host Wi-Fi query has a feature row");
        let documented: BTreeSet<_> = row
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
            .filter(|token| token.starts_with("TC-") || token.starts_with("DC-"))
            .collect();
        assert_eq!(documented, BTreeSet::from(["TC-09", "TC-22"]));
    }
    assert_eq!(CommandId::Tc22.spec().risk, Risk::Query);
    assert_eq!(
        CommandId::Tc22.spec().confidence,
        Confidence::DeviceAnalysis
    );
    assert!(CommandId::Tc22.spec().owner_confirmation.is_none());
    assert!(!Operation::Tracking.commands().contains(&CommandId::Tc22));
}

fn rust_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("read command source directory") {
        let entry = entry.expect("read command source directory entry");
        if entry
            .file_type()
            .expect("read command source file type")
            .is_dir()
        {
            rust_files(&entry.path(), files);
        } else if entry
            .path()
            .extension()
            .is_some_and(|extension| extension == "rs")
        {
            files.push(entry.path());
        }
    }
}

#[test]
fn report_encoding_is_confined_to_the_documented_dongle_encoder() {
    let source = Path::new(CRATE_ROOT).join("src");
    let assembly = source.join("unverified").join("dongle.rs");
    let mut files = Vec::new();
    rust_files(&source, &mut files);
    let encoders: Vec<_> = files
        .into_iter()
        .filter(|file| {
            let rust = fs::read_to_string(file).expect("read command source");
            if rust.contains("Report::from_encoded") {
                assert!(rust.contains("fn assemble_text_report"));
                true
            } else {
                false
            }
        })
        .collect();
    assert_eq!(encoders, [assembly]);
}

#[test]
fn only_documented_pairing_and_startup_wake_builders_are_exposed() {
    let source = Path::new(CRATE_ROOT).join("src/unverified/dongle.rs");
    let rust = fs::read_to_string(source).expect("read trial dongle source");
    let exposed: BTreeSet<_> = rust
        .lines()
        .filter_map(|line| line.strip_prefix("pub fn "))
        .filter_map(|signature| signature.split_once('(').map(|(name, _)| name))
        .collect();
    assert_eq!(
        exposed,
        BTreeSet::from([
            "close_pairing",
            "open_pairing",
            "query_pairing_slots",
            "query_wake_slots",
            "unpair_slot",
            "wake_departing_slot",
            "wake_recorded_slots"
        ]),
    );
}

#[test]
fn startup_wake_builders_are_called_only_in_the_wake_runtime() {
    let workspace = Path::new(CRATE_ROOT).join("../..");
    let runtime = workspace.join("crates/openut-runtime/src");
    let wake = runtime.join("wake.rs");
    let mut files = Vec::new();
    rust_files(&workspace.join("src"), &mut files);
    rust_files(&runtime, &mut files);
    for path in files {
        let source: String = fs::read_to_string(&path)
            .expect("read Rust source")
            .split_whitespace()
            .collect();
        for builder in [
            "query_wake_slots(",
            "wake_recorded_slots(",
            "wake_departing_slot(",
        ] {
            assert_eq!(
                source.matches(builder).count(),
                usize::from(path == wake),
                "unexpected call sites for {builder} in {}",
                path.display(),
            );
        }
    }
}

#[test]
fn cargo_metadata_has_no_trial_feature() {
    let output = Command::new(env!("CARGO"))
        .current_dir(Path::new(CRATE_ROOT).join("../.."))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
            "--locked",
        ])
        .output()
        .expect("run Cargo metadata for the workspace");
    assert!(output.status.success(), "Cargo metadata failed");
    let metadata = std::str::from_utf8(&output.stdout).expect("Cargo outputs UTF-8");
    assert!(!metadata.contains("unverified-commands"));
}

#[test]
fn pairing_builders_are_called_only_in_the_pairing_runtime() {
    let workspace = Path::new(CRATE_ROOT).join("../..");
    let runtime = workspace.join("crates/openut-runtime/src");
    let pairing = runtime.join("pairing.rs");
    let builders = [
        "query_pairing_slots(",
        "open_pairing(",
        "close_pairing(",
        "unpair_slot(",
    ];
    let mut files = Vec::new();
    rust_files(&workspace.join("src"), &mut files);
    rust_files(&runtime, &mut files);
    for path in files {
        let source: String = fs::read_to_string(&path)
            .expect("read Rust source")
            .split_whitespace()
            .collect();
        for builder in builders {
            assert_eq!(
                source.matches(builder).count(),
                usize::from(path == pairing),
                "unexpected call sites for {builder} in {}",
                path.display()
            );
        }
    }
}

#[test]
fn power_off_assembly_is_called_only_by_the_power_flow() {
    let workspace = Path::new(CRATE_ROOT).join("../..");
    let runtime = workspace.join("crates/openut-runtime/src");
    let power = runtime.join("power.rs");
    let mut files = Vec::new();
    rust_files(&workspace.join("src"), &mut files);
    rust_files(&runtime, &mut files);
    for path in files {
        let source = fs::read_to_string(&path).expect("read Rust source");
        assert_eq!(
            source.matches("TrackerCommand::PowerOff").count(),
            usize::from(path == power),
            "unexpected power-off assembly in {}",
            path.display(),
        );
        if path == power {
            assert!(!source.contains("PcCommand"));
        }
    }
    assert_eq!(CommandId::Tc41.spec().risk, Risk::UserActionOnly);
}

#[test]
fn obsolete_trial_marker_is_not_linked() {
    // Assemble at runtime so the absence check does not inject the old marker.
    let marker = format!("OPENUT-UNVERIFIED-{}-BUILD", black_box("COMMANDS"));
    let executable = std::env::current_exe().expect("locate current test executable");
    let binary = fs::read(executable).expect("read current test executable");
    assert!(
        !binary
            .windows(marker.len())
            .any(|bytes| bytes == marker.as_bytes())
    );
}
