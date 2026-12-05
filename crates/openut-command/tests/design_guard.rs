use std::collections::BTreeSet;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::Command;

use openut_command::{COMMANDS, CommandId, Confidence, Risk, tracker_builder};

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
    }
    let catalog: BTreeSet<_> = COMMANDS.iter().map(|spec| spec.id.as_str()).collect();
    assert_eq!(COMMANDS.len(), catalog.len(), "duplicate catalog ID");
    assert_eq!(catalog, documented);
}

#[test]
fn lookup_only_exposes_approved_trial_tracker_builders_in_an_opt_in_build() {
    let trial_trackers = [
        CommandId::Tc02,
        CommandId::Tc05,
        CommandId::Tc06,
        CommandId::Tc07,
        CommandId::Tc08,
        CommandId::Tc09,
        CommandId::Tc10,
        CommandId::Tc11,
        CommandId::Tc12,
        CommandId::Tc14,
        CommandId::Tc02m,
        CommandId::Tc33,
        CommandId::Tc34,
        CommandId::Tc41,
        CommandId::Tc50,
    ];
    for spec in COMMANDS {
        let catalog_allows_builder =
            cfg!(feature = "unverified-commands") && trial_trackers.contains(&spec.id);
        assert_eq!(
            tracker_builder(spec.id).is_some(),
            catalog_allows_builder,
            "{}",
            spec.id,
        );
        if catalog_allows_builder {
            assert!(!spec.risk.is_prohibited(), "{}", spec.id);
            assert!(spec.owner_confirmation.is_none(), "{}", spec.id);
        }
    }
    for id in [
        CommandId::Dc03a,
        CommandId::Dc03c,
        CommandId::Dc03e,
        CommandId::Dc04,
    ] {
        assert!(tracker_builder(id).is_none(), "{id}");
        assert_eq!(id.spec().risk, Risk::UserActionOnly, "{id}");
        assert!(id.spec().owner_confirmation.is_none(), "{id}");
    }
    assert!(CommandId::Dc03d.spec().risk.is_prohibited());
    assert!(tracker_builder(CommandId::Tc22).is_none());
    assert_eq!(CommandId::Tc22.spec().risk, Risk::Query);
    assert_eq!(
        CommandId::Tc22.spec().confidence,
        Confidence::DeviceAnalysis
    );
    for id in [CommandId::Tc02m, CommandId::Tc33, CommandId::Tc34] {
        assert_eq!(id.spec().risk, Risk::UserActionOnly, "{id}");
    }
    assert_eq!(CommandId::Tc50.spec().risk, Risk::StateChanging);
    assert!(CommandId::Tc31.spec().risk.is_prohibited());
    for (id, risk) in [
        (CommandId::Dc04w, Risk::Query),
        (CommandId::Dc03w, Risk::StateChanging),
        (CommandId::Dc03p, Risk::StateChanging),
        (CommandId::Dc03b, Risk::StateChanging),
    ] {
        assert_eq!(id.spec().risk, risk);
        assert_eq!(id.spec().confidence, Confidence::DeviceAnalysis);
        assert!(id.spec().owner_confirmation.is_none());
        assert!(tracker_builder(id).is_none());
    }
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
fn trial_report_assembly_is_behind_its_module_gate() {
    let source = Path::new(CRATE_ROOT).join("src");
    let module_root = source.join("lib.rs");
    let trial_assembly = source.join("unverified").join("dongle.rs");
    let mut files = Vec::new();
    rust_files(&source, &mut files);
    let mut encoders = Vec::new();
    let mut module_declarations = Vec::new();
    for file in files {
        let rust = fs::read_to_string(&file).expect("read command source");
        if rust.contains("mod unverified") {
            assert_eq!(
                rust.matches("mod unverified").count(),
                1,
                "the trial module must have one declaration"
            );
            assert!(
                rust.lines()
                    .map(str::trim)
                    .zip(rust.lines().skip(1).map(str::trim))
                    .any(|(gate, declaration)| gate
                        == r#"#[cfg(feature = "unverified-commands")]"#
                        && declaration == "mod unverified;")
            );
            module_declarations.push(file.clone());
        }
        if rust.contains("Report::from_encoded") {
            assert!(rust.contains("fn assemble_text_report"));
            encoders.push(file);
        }
    }
    assert_eq!(module_declarations, [module_root]);
    assert_eq!(encoders, [trial_assembly]);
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
fn cargo_only_enables_trial_commands_through_the_explicit_app_feature() {
    // Ask Cargo to parse every workspace manifest, including target-specific and
    // inactive optional dependencies. Reject extra references even when they
    // would only reach the trial feature through several other feature aliases.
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
    assert_eq!(
        metadata
            .matches(r#""unverified-commands":["dep:openut-dongle"]"#)
            .count(),
        1,
        "the command crate opts the RF status decoder into trial builds"
    );
    assert_eq!(
        metadata
            .matches(r#""unverified-commands":["openut-command/unverified-commands"]"#)
            .count(),
        1,
        "only the pairing runtime forwards the explicit feature to the command crate"
    );
    assert_eq!(
        metadata
            .matches(r#""unverified-commands":["openut-command/unverified-commands","openut-runtime/unverified-commands"]"#)
            .count(),
        1,
        "the app forwards its explicitly selected feature to both trial crates"
    );
    assert_eq!(
        metadata.matches(r#""unverified-commands""#).count(),
        3,
        "no default, dependency, or other local feature enables trial commands"
    );
    assert_eq!(
        metadata.matches(r#"/unverified-commands""#).count(),
        3,
        "no other feature forwards trial commands to a dependency"
    );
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
fn build_marker_is_linked_only_with_trial_commands() {
    // Assemble at run time so the guard itself doesn't inject the marker.
    let marker = format!("OPENUT-UNVERIFIED-{}-BUILD", black_box("COMMANDS"));
    #[cfg(feature = "unverified-commands")]
    assert_eq!(black_box(openut_command::TRIAL_BUILD_MARKER), marker);

    let executable = std::env::current_exe().expect("locate current test executable");
    let binary = fs::read(executable).expect("read current test executable");
    let present = binary
        .windows(marker.len())
        .any(|bytes| bytes == marker.as_bytes());
    assert_eq!(present, cfg!(feature = "unverified-commands"));
}
