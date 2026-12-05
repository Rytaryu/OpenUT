//! Trusted, immutable build metadata and its user-facing representations.

#[path = "build_info/input.rs"]
mod input;

pub use input::{BuildInfo, BuildKind, ReleaseTagMismatch};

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
    /// Four lines until the feature catalogue is connected by REL-8.
    pub fn version_output(self) -> String {
        format!(
            "OpenUT {}\nコミット {}\n種類 {}\n使える機能 なし（読むだけ）\n",
            self.version,
            self.commit,
            self.kind.label()
        )
    }

    pub fn startup_line(self) -> String {
        format!(
            "OpenUT {}　コミット {}　種類 {}",
            self.version,
            self.commit,
            self.kind.label()
        )
    }

    /// Two spaces delimit fields; the renderer supplies the 16 px gaps.
    pub fn settings_text(self) -> String {
        format!(
            "{}  {}  コミット {}",
            self.version,
            self.kind.label(),
            self.commit
        )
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
    fn the_same_metadata_is_kept_separate_in_every_representation() {
        let info =
            BuildInfo::from_environment("0.1.0-beta.1", Some(SHA), Some("v0.1.0-beta.1")).unwrap();
        assert_eq!(
            info.version_output(),
            "OpenUT 0.1.0-beta.1\nコミット 1234567\n種類 リリース\n使える機能 なし（読むだけ）\n"
        );
        assert_eq!(
            info.startup_line(),
            "OpenUT 0.1.0-beta.1　コミット 1234567　種類 リリース"
        );
        assert_eq!(
            info.settings_text(),
            "0.1.0-beta.1  リリース  コミット 1234567"
        );
        assert_eq!(
            info.guide_url(),
            "https://github.com/Rytaryu/OpenUT/tree/v0.1.0-beta.1/docs/guide"
        );
        let development = BuildInfo {
            kind: BuildKind::Development,
            ..info
        };
        assert_eq!(development.version_output().lines().count(), 4);
        assert_eq!(
            development.guide_url(),
            "https://github.com/Rytaryu/OpenUT/tree/main/docs/guide"
        );
    }
}
