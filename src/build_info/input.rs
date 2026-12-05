//! Build metadata validation shared with Cargo's build script.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BuildKind {
    Development,
    Release,
}

impl BuildKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Development => "開発版",
            Self::Release => "リリース",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BuildInfo<'a> {
    pub version: &'a str,
    pub commit: &'a str,
    pub kind: BuildKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReleaseTagMismatch;

impl fmt::Display for ReleaseTagMismatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("OPENUT_RELEASE_TAG must match v<CARGO_PKG_VERSION>")
    }
}

impl<'a> BuildInfo<'a> {
    /// The package version stays unchanged in both kinds of build.
    pub fn from_environment(
        version: &'a str,
        github_sha: Option<&'a str>,
        release_tag: Option<&str>,
    ) -> Result<Self, ReleaseTagMismatch> {
        let kind = match release_tag {
            None => BuildKind::Development,
            Some(tag) if tag.strip_prefix('v') == Some(version) => BuildKind::Release,
            Some(_) => return Err(ReleaseTagMismatch),
        };
        let commit = github_sha
            .filter(|sha| sha.len() == 40 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
            // Validated ASCII makes this byte boundary safe.
            .map_or("不明", |sha| &sha[..7]);
        Ok(Self {
            version,
            commit,
            kind,
        })
    }
}
