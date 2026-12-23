//! Release channels and experimental feature stages, without I/O or preferences.

use semver::Version;

use crate::build_info::BuildKind;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Channel {
    Stable,
    Beta,
}

/// The running build determines feature availability; update preferences do not.
pub fn channel(version: &str, kind: BuildKind) -> Channel {
    if kind == BuildKind::Development {
        return Channel::Beta;
    }
    match Version::parse(version) {
        Ok(version) if version.major == 0 || !version.pre.is_empty() => Channel::Beta,
        // Package versions are valid SemVer. Unexpected input keeps experiments off.
        _ => Channel::Stable,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Beta,
    Stable,
}

impl Stage {
    pub fn available(self, channel: Channel) -> bool {
        self == Self::Stable || channel == Channel::Beta
    }

    /// A beta feature keeps its previous behavior on stable builds, including
    /// when an experimental preference was retained by a different build.
    pub fn value<T>(
        self,
        channel: Channel,
        configured: Option<T>,
        experimental: T,
        previous: T,
    ) -> T {
        if self.available(channel) {
            configured.unwrap_or(experimental)
        } else {
            previous
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Experiment {
    pub name: &'static str,
    pub setting: &'static str,
    pub stage: Stage,
}

/// Feature enrollment is a separate release decision (REL-13).
pub const EXPERIMENTS: &[Experiment] = &[];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_build_kind_and_version_determine_the_channel() {
        for version in ["0.2.0", "1.0.0", "1.1.0-beta.1", "1.1.0", "invalid"] {
            assert_eq!(channel(version, BuildKind::Development), Channel::Beta);
        }
        for (version, expected) in [
            ("0.2.0", Channel::Beta),
            ("1.1.0-beta.1", Channel::Beta),
            ("1.0.0", Channel::Stable),
            ("1.1.0", Channel::Stable),
            ("invalid", Channel::Stable),
        ] {
            assert_eq!(channel(version, BuildKind::Release), expected);
        }
    }

    #[test]
    fn synthetic_stages_respect_the_channel_default_and_retained_preference() {
        let items = [
            Experiment {
                name: "synthetic beta",
                setting: "synthetic.beta",
                stage: Stage::Beta,
            },
            Experiment {
                name: "synthetic stable",
                setting: "synthetic.stable",
                stage: Stage::Stable,
            },
        ];
        for item in items {
            for channel in [Channel::Stable, Channel::Beta] {
                for configured in [None, Some(false), Some(true)] {
                    let available = item.stage == Stage::Stable || channel == Channel::Beta;
                    assert_eq!(item.stage.available(channel), available);
                    assert_eq!(
                        item.stage.value(channel, configured, true, false),
                        available && configured.unwrap_or(true)
                    );
                    // The policy is independent of which value is experimental.
                    assert_eq!(
                        item.stage.value(channel, configured, false, true),
                        !available || configured.unwrap_or(false)
                    );
                }
            }
        }
    }

    #[test]
    fn the_initial_registry_is_empty_and_names_and_settings_are_unique() {
        assert!(EXPERIMENTS.is_empty());
        let mut names = std::collections::HashSet::new();
        let mut settings = std::collections::HashSet::new();
        for item in EXPERIMENTS {
            assert!(names.insert(item.name));
            assert!(settings.insert(item.setting));
        }
    }
}
