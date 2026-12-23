//! Trusted, immutable build metadata and its user-facing representations.

#[path = "build_info/input.rs"]
mod input;

pub use input::{BuildInfo, BuildKind, ReleaseTagMismatch};

use openut_command::{COMMANDS, CommandSpec, FeatureSet};

/// Default availability does not depend on historical owner confirmation records.
pub fn confirmed_features() -> FeatureSet {
    FeatureSet::available(true, false, COMMANDS)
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
    pub fn channel(self) -> crate::experiment::Channel {
        crate::experiment::channel(self.version, self.kind)
    }

    pub fn version_output(self) -> String {
        self.version_output_for_catalog(COMMANDS)
    }

    /// Reports include the four stable identity and available-feature lines.
    pub fn environment_header(self) -> String {
        self.header_with_features(confirmed_features())
    }

    fn header_with_features(self, available: FeatureSet) -> String {
        let labels = available.labels();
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
        self.header_with_features(FeatureSet::available(true, false, catalog))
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

    /// Driver recovery procedures follow the same reference as the running build.
    pub fn driver_guide_url(self) -> String {
        let reference = match self.kind {
            BuildKind::Development => "main".to_owned(),
            BuildKind::Release => format!("v{}", self.version),
        };
        format!("https://github.com/Rytaryu/OpenUT/blob/{reference}/docs/guide/steamvr-driver.md")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "1234567890abcdef1234567890abcdef12345678";

    #[test]
    fn running_channel_does_not_change_identity_output() {
        for kind in [BuildKind::Development, BuildKind::Release] {
            for version in ["0.2.0", "1.0.0", "1.1.0-beta.1"] {
                let info = BuildInfo {
                    version,
                    kind,
                    commit: "1234567",
                };
                assert_eq!(info.channel(), crate::experiment::channel(version, kind));
                assert_eq!(info.version_output().lines().count(), 4);
                assert_eq!(
                    info.startup_line(),
                    format!("OpenUT {version}　コミット 1234567　種類 {}", kind.label())
                );
            }
        }
    }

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
    fn both_build_kinds_report_all_features_independently_of_confirmation_records() {
        use openut_command::OwnerConfirmation;
        let mut unconfirmed = COMMANDS.to_vec();
        for spec in &mut unconfirmed {
            spec.owner_confirmation = None;
        }
        let mut confirmed = unconfirmed.clone();
        for spec in &mut confirmed {
            if spec.risk.can_be_confirmed() {
                spec.owner_confirmation = Some(OwnerConfirmation {
                    date: "2026-01-01",
                    issue_or_pr: 1,
                });
            }
        }
        for catalog in [COMMANDS, unconfirmed.as_slice(), confirmed.as_slice(), &[]] {
            for kind in [BuildKind::Development, BuildKind::Release] {
                let info = BuildInfo {
                    version: "0.1.0-beta.1",
                    commit: "1234567",
                    kind,
                };
                let output = info.version_output_for_catalog(catalog);
                assert_eq!(output.lines().count(), 4);
                assert_eq!(
                    output.lines().nth(3),
                    Some(
                        "使える機能 トラッキング、ペアリング、セットアップ、電源の操作、ホストへの問い合わせ"
                    )
                );
                assert!(!output.contains("確かめる前"));
            }
        }
    }

    #[test]
    fn actual_catalog_reports_all_features_for_release_and_development() {
        let release =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        assert_eq!(
            release.version_output(),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 リリース\n使える機能 トラッキング、ペアリング、セットアップ、電源の操作、ホストへの問い合わせ\n"
        );
        let development = BuildInfo {
            kind: BuildKind::Development,
            ..release
        };
        assert_eq!(
            development.version_output(),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 開発版\n使える機能 トラッキング、ペアリング、セットアップ、電源の操作、ホストへの問い合わせ\n"
        );
        assert_eq!(
            development.environment_header(),
            development.version_output()
        );
    }

    #[test]
    fn driver_help_opens_the_manual_for_the_running_build_reference() {
        let release =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        assert_eq!(
            release.driver_guide_url(),
            "https://github.com/Rytaryu/OpenUT/blob/v0.1.0-beta.1/docs/guide/steamvr-driver.md"
        );
        let development = BuildInfo {
            kind: BuildKind::Development,
            ..release
        };
        assert_eq!(
            development.driver_guide_url(),
            "https://github.com/Rytaryu/OpenUT/blob/main/docs/guide/steamvr-driver.md"
        );
        assert_ne!(release.driver_guide_url(), release.guide_url());
        assert_ne!(development.driver_guide_url(), development.guide_url());
    }

    #[test]
    fn settings_hide_build_metadata_while_diagnostic_outputs_preserve_it() {
        let info =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        assert_eq!(
            info.version_output_for_catalog(&[]),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 リリース\n使える機能 トラッキング、ペアリング、セットアップ、電源の操作、ホストへの問い合わせ\n"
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
            4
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
