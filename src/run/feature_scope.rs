//! Capture one immutable capability decision for desktop controls and the sender.

pub use openut_command::FeatureSet;
use openut_command::{COMMANDS, Operation};

use super::RunOptions;

/// Constructed only from the compiled build identity and its startup settings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedFeatures {
    features: FeatureSet,
    starting_unconfirmed: bool,
}

impl SelectedFeatures {
    pub const fn starting_unconfirmed(self) -> bool {
        self.starting_unconfirmed
    }
}

fn capture_selection(
    kind: crate::build_info::BuildKind,
    integrated: bool,
    read_unconfirmed: impl FnOnce() -> bool,
) -> SelectedFeatures {
    if !integrated {
        return SelectedFeatures {
            features: FeatureSet::none(),
            starting_unconfirmed: false,
        };
    }
    let release = kind == crate::build_info::BuildKind::Release;
    let starting_unconfirmed = !release && read_unconfirmed();
    SelectedFeatures {
        features: FeatureSet::available(release, starting_unconfirmed, COMMANDS),
        starting_unconfirmed,
    }
}

pub fn prepare_options(mut options: RunOptions) -> RunOptions {
    if !options.integrated || options.selection.is_none() {
        options.selection = Some(capture_selection(
            crate::build_info::current().kind,
            options.integrated,
            || {
                let paths = crate::paths::AppPaths::resolve(options.config_path.as_deref(), None);
                crate::config::ReleaseSettings::read(paths.config.as_deref()).unconfirmed_commands
            },
        ));
    }
    options
}

pub fn enabled_features(options: &RunOptions) -> FeatureSet {
    if !options.integrated {
        return FeatureSet::none();
    }
    options
        .selection
        .map_or_else(FeatureSet::none, |selection| selection.features)
}

pub fn starting_unconfirmed(options: &RunOptions) -> bool {
    options.integrated
        && options
            .selection
            .is_some_and(SelectedFeatures::starting_unconfirmed)
}

pub fn operation_scope(features: FeatureSet) -> openut_runtime::operations::Scope {
    openut_runtime::operations::Scope {
        pairing: features.contains(Operation::Pairing),
        setup: features.contains(Operation::Setup),
        power: features.contains(Operation::Power),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_start_never_selects_commands_even_with_a_preselected_gui_capability() {
        let options = prepare_options(RunOptions {
            integrated: false,
            selection: Some(SelectedFeatures {
                features: FeatureSet::all(),
                starting_unconfirmed: true,
            }),
            ..RunOptions::default()
        });
        assert_eq!(enabled_features(&options), FeatureSet::none());
        assert!(!starting_unconfirmed(&options));
    }

    #[test]
    fn releases_and_console_launches_do_not_read_the_development_switch() {
        use crate::build_info::BuildKind;
        let release = capture_selection(BuildKind::Release, true, || {
            panic!("release must not read development settings")
        });
        assert!(!release.starting_unconfirmed());
        assert_eq!(
            release.features,
            FeatureSet::available(true, false, COMMANDS)
        );
        let console = capture_selection(BuildKind::Development, false, || {
            panic!("console must not read development settings")
        });
        assert_eq!(console.features, FeatureSet::none());
    }

    #[test]
    fn changing_the_saved_switch_does_not_change_this_runs_captured_permissions()
    -> std::io::Result<()> {
        let directory = crate::paths::TestDirectory::new()?;
        let path = directory.0.join("synthetic-config.toml");
        std::fs::write(&path, "[develop]\nunconfirmed_commands = true\n")?;
        let prepared = prepare_options(RunOptions {
            integrated: true,
            config_path: Some(path.clone()),
            ..RunOptions::default()
        });
        let features = enabled_features(&prepared);
        let starting = starting_unconfirmed(&prepared);
        std::fs::write(&path, "[develop]\nunconfirmed_commands = false\n")?;
        let prepared_again = prepare_options(prepared);
        assert_eq!(enabled_features(&prepared_again), features);
        assert_eq!(starting_unconfirmed(&prepared_again), starting);
        let next_run = prepare_options(RunOptions {
            integrated: true,
            config_path: Some(path),
            ..RunOptions::default()
        });
        assert!(!starting_unconfirmed(&next_run));
        assert_eq!(
            enabled_features(&next_run),
            FeatureSet::available(true, false, COMMANDS)
        );
        Ok(())
    }

    #[test]
    fn controls_and_send_queue_share_one_captured_selection() {
        let options = RunOptions {
            integrated: true,
            selection: Some(SelectedFeatures {
                features: FeatureSet::all(),
                starting_unconfirmed: true,
            }),
            ..RunOptions::default()
        };
        let prepared = prepare_options(options);
        assert_eq!(enabled_features(&prepared), FeatureSet::all());
        assert!(starting_unconfirmed(&prepared));
        let scope = operation_scope(enabled_features(&prepared));
        assert!(scope.pairing && scope.setup && scope.power);
    }
}
