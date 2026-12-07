//! Capture one immutable capability decision for desktop controls and the sender.

pub use openut_command::FeatureSet;
use openut_command::{COMMANDS, Operation};

use super::RunOptions;

/// Desktop modes use the compiled command catalog without consulting preferences.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedFeatures {
    features: FeatureSet,
}

fn capture_selection(integrated: bool) -> SelectedFeatures {
    SelectedFeatures {
        features: if integrated {
            FeatureSet::available(false, false, COMMANDS)
        } else {
            FeatureSet::none()
        },
    }
}

pub fn prepare_options(mut options: RunOptions) -> RunOptions {
    if !options.integrated || options.selection.is_none() {
        options.selection = Some(capture_selection(options.integrated));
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
            }),
            ..RunOptions::default()
        });
        assert_eq!(enabled_features(&options), FeatureSet::none());
    }

    #[test]
    fn desktop_launch_without_configuration_enables_all_controls_and_commands() {
        let options = prepare_options(RunOptions {
            integrated: true,
            ..RunOptions::default()
        });
        assert_eq!(enabled_features(&options), FeatureSet::all());
        let scope = operation_scope(enabled_features(&options));
        assert!(scope.pairing && scope.setup && scope.power);
    }

    #[test]
    fn legacy_saved_switch_cannot_change_captured_or_next_runs_permissions() -> std::io::Result<()>
    {
        let directory = crate::paths::TestDirectory::new()?;
        let path = directory.0.join("synthetic-config.toml");
        for value in ["false", "true", "'obsolete'", "[]"] {
            std::fs::write(
                &path,
                format!("[develop]\nunconfirmed_commands = {value}\n"),
            )?;
            let prepared = prepare_options(RunOptions {
                integrated: true,
                config_path: Some(path.clone()),
                ..RunOptions::default()
            });
            assert_eq!(enabled_features(&prepared), FeatureSet::all());
            assert_eq!(
                enabled_features(&prepare_options(prepared)),
                FeatureSet::all()
            );
        }
        Ok(())
    }
}
