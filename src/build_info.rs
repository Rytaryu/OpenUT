//! Trusted, immutable build metadata and its user-facing representations.

#[path = "build_info/input.rs"]
mod input;

pub use input::{BuildInfo, BuildKind, ReleaseTagMismatch};

use openut_command::{COMMANDS, CommandSpec, FeatureSet, Operation};

pub fn confirmed_features() -> FeatureSet {
    FeatureSet::available(true, false, COMMANDS)
}

pub fn unconfirmed_features() -> Vec<Operation> {
    let confirmed = confirmed_features();
    Operation::ALL
        .into_iter()
        .filter(|operation| !confirmed.contains(*operation))
        .collect()
}

pub fn current() -> BuildInfo<'static> {
    BuildInfo {
        version: crate::VERSION,
        commit: env!("OPENUT_BUILD_COMMIT"),
        kind: match env!("OPENUT_BUILD_KIND") {
            "リリース" => BuildKind::Release,
            _ => BuildKind::Development,
        },
    }
}

impl BuildInfo<'_> {
    pub fn version_output(self) -> String {
        self.version_output_for_catalog(COMMANDS)
    }

    /// Reports include only the four stable identity and confirmed-feature lines.
    pub fn environment_header(self) -> String {
        self.header_with_confirmed(confirmed_features())
    }

    fn header_with_confirmed(self, confirmed: FeatureSet) -> String {
        let labels = confirmed.labels();
        let features = if labels.is_empty() {
            "なし（読むだけ）".to_owned()
        } else {
            labels.join("、")
        };
        format!(
            "OpenUT {}\nコミット {}\n種類 {}\n使える機能 {features}\n",
            self.version,
            self.commit,
            self.kind.label()
        )
    }

    fn version_output_for_catalog(self, catalog: &[CommandSpec]) -> String {
        let confirmed = FeatureSet::available(true, false, catalog);
        let mut output = self.header_with_confirmed(confirmed);
        if self.kind == BuildKind::Development {
            let unconfirmed: Vec<_> = Operation::ALL
                .into_iter()
                .filter(|operation| !confirmed.contains(*operation))
                .map(Operation::label)
                .collect();
            if !unconfirmed.is_empty() {
                output.push_str(&format!(
                    "確かめる前 {}（設定で入れたときだけ）\n",
                    unconfirmed.join("、")
                ));
            }
        }
        output
    }

    pub fn startup_line(self) -> String {
        format!(
            "OpenUT {}　コミット {}　種類 {}",
            self.version,
            self.commit,
            self.kind.label()
        )
    }

    /// Settings show the package version; diagnostic outputs retain build metadata.
    pub fn settings_text(self) -> String {
        self.version.to_owned()
    }

    pub fn guide_url(self) -> String {
        let reference = match self.kind {
            BuildKind::Development => "main".to_owned(),
            BuildKind::Release => format!("v{}", self.version),
        };
        format!("https://github.com/Rytaryu/OpenUT/tree/{reference}/docs/guide")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "1234567890abcdef1234567890abcdef12345678";

    #[test]
    fn release_tags_must_match_the_unmodified_package_version() {
        for version in ["0.0.0", "0.1.0-beta.1", "0.1.0-beta.10"] {
            let tag = format!("v{version}");
            let release = BuildInfo::from_environment(version, Some(SHA), Some(&tag)).unwrap();
            let development = BuildInfo::from_environment(version, Some(SHA), None).unwrap();
            assert_eq!(release.version, version);
            assert_eq!(development.version, version);
            assert_eq!(release.kind, BuildKind::Release);
            assert_eq!(development.kind, BuildKind::Development);
            for tag in [
                "",
                "0.1.0-beta.1",
                "v9.9.9",
                "v0.1.0-beta.1+dev",
                "v0.1.0-beta.1\n",
            ] {
                assert!(BuildInfo::from_environment(version, Some(SHA), Some(tag)).is_err());
            }
        }
    }

    #[test]
    fn only_a_complete_ascii_hex_commit_is_displayed() {
        for sha in [
            None,
            Some(""),
            Some("1234567"),
            Some("../private"),
            Some("gggggggggggggggggggggggggggggggggggggggg"),
            Some("é234567890abcdef1234567890abcdef12345678"),
        ] {
            assert_eq!(
                BuildInfo::from_environment("0.1.0", sha, None)
                    .unwrap()
                    .commit,
                "不明"
            );
        }
        for sha in [SHA, "ABCDEF1234567890ABCDEF1234567890ABCDEF12"] {
            assert_eq!(
                BuildInfo::from_environment("0.1.0", Some(sha), None)
                    .unwrap()
                    .commit,
                &sha[..7]
            );
        }
    }

    #[test]
    fn confirmed_and_development_only_features_come_from_the_same_catalogue() {
        use openut_command::{OwnerConfirmation, Risk};
        let mut catalog = COMMANDS.to_vec();
        for spec in &mut catalog {
            spec.owner_confirmation = None;
            if Operation::Pairing.commands().contains(&spec.id) {
                spec.owner_confirmation = Some(OwnerConfirmation {
                    date: "2026-01-01",
                    issue_or_pr: 1,
                });
            }
        }
        let release =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        let development = BuildInfo {
            kind: BuildKind::Development,
            ..release
        };
        let released = release.version_output_for_catalog(&catalog);
        assert_eq!(released.lines().count(), 4);
        assert_eq!(released.lines().nth(3), Some("使える機能 ペアリング"));
        let developing = development.version_output_for_catalog(&catalog);
        assert_eq!(developing.lines().count(), 5);
        assert_eq!(developing.lines().nth(3), Some("使える機能 ペアリング"));
        assert_eq!(
            developing.lines().nth(4),
            Some(
                "確かめる前 トラッキング、セットアップ、電源の操作、ホストへの問い合わせ（設定で入れたときだけ）"
            )
        );
        for spec in &mut catalog {
            if Operation::ALL
                .into_iter()
                .any(|operation| operation.commands().contains(&spec.id))
            {
                spec.risk = Risk::StateChanging;
                spec.owner_confirmation = Some(OwnerConfirmation {
                    date: "2026-01-01",
                    issue_or_pr: 1,
                });
            }
        }
        assert_eq!(
            development
                .version_output_for_catalog(&catalog)
                .lines()
                .count(),
            4
        );
    }

    #[test]
    fn actual_catalog_reports_only_power_for_release_and_development() {
        let release =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        assert_eq!(
            release.version_output(),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 リリース\n使える機能 電源の操作\n"
        );
        let development = BuildInfo {
            kind: BuildKind::Development,
            ..release
        };
        assert_eq!(
            development.version_output(),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 開発版\n使える機能 電源の操作\n確かめる前 トラッキング、ペアリング、セットアップ、ホストへの問い合わせ（設定で入れたときだけ）\n"
        );
        assert_eq!(development.environment_header().lines().count(), 4);
    }

    #[test]
    fn settings_hide_build_metadata_while_diagnostic_outputs_preserve_it() {
        let info =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        assert_eq!(
            info.version_output_for_catalog(&[]),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 リリース\n使える機能 なし（読むだけ）\n"
        );
        assert_eq!(
            info.startup_line(),
            "OpenUT 0.1.0-beta.1　コミット 1234567　種類 リリース"
        );
        assert_eq!(info.settings_text(), "0.1.0-beta.1");
        assert_eq!(
            info.guide_url(),
            "https://github.com/Rytaryu/OpenUT/tree/v0.1.0-beta.1/docs/guide"
        );
        let development = BuildInfo {
            kind: BuildKind::Development,
            ..info
        };
        assert_eq!(
            development.version_output_for_catalog(&[]).lines().count(),
            5
        );
        assert_eq!(development.environment_header().lines().count(), 4);
        assert_eq!(development.settings_text(), "0.1.0-beta.1");
        for metadata in [development.environment_header(), development.startup_line()] {
            assert!(metadata.contains("コミット 1234567"));
            assert!(metadata.contains("種類 開発版"));
        }
        assert_eq!(
            development.guide_url(),
            "https://github.com/Rytaryu/OpenUT/tree/main/docs/guide"
        );
    }
}
