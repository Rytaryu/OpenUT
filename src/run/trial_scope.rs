//! Immutable command scopes for the explicitly selected trial operation.

use openut_command::CommandId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trial {
    K4,
    K5,
    K6,
    W14,
    Mvp,
}

struct TrialDefinition {
    name: &'static str,
    operations: &'static [TrialOperation],
}

// The rows follow Trial's discriminants; command lists belong to operations below.
const TRIALS: [TrialDefinition; 5] = [
    TrialDefinition {
        name: "K4",
        operations: &[TrialOperation::Tracking],
    },
    TrialDefinition {
        name: "K5",
        operations: &[TrialOperation::Tracking, TrialOperation::Pairing],
    },
    TrialDefinition {
        name: "K6",
        operations: &[TrialOperation::Tracking, TrialOperation::Setup],
    },
    TrialDefinition {
        name: "W14",
        operations: &[TrialOperation::Tracking, TrialOperation::Power],
    },
    TrialDefinition {
        name: "MVP",
        operations: &[
            TrialOperation::Tracking,
            TrialOperation::Pairing,
            TrialOperation::Setup,
            TrialOperation::Power,
        ],
    },
];

impl Trial {
    pub const fn as_str(self) -> &'static str {
        TRIALS[self as usize].name
    }

    pub fn scope(self) -> TrialScope {
        TrialScope { trial: self }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrialOperation {
    Tracking,
    Pairing,
    Setup,
    Power,
}

impl TrialOperation {
    pub fn commands(self) -> &'static [CommandId] {
        use CommandId::*;
        match self {
            Self::Tracking => &[
                Dc04w, Dc03w, Dc03p, Tc05, Tc08, Tc07, Tc06, Tc11, Tc09, Tc02, Tc10, Tc14, Tc12,
            ],
            Self::Pairing => &[Dc04, Dc03a, Dc03c, Dc03e],
            Self::Setup => &[Tc50, Tc09, Tc11, Tc02m, Tc34, Tc33],
            Self::Power => &[Tc41],
        }
    }

    fn startup_label(self) -> &'static str {
        match self {
            Self::Tracking => "トラッキングで送る命令",
            Self::Pairing => "ペアリングを操作したときに送る命令",
            Self::Setup => "セットアップで送る命令",
            Self::Power => "電源のボタンを操作したときだけ送る命令",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrialScope {
    trial: Trial,
}

impl TrialScope {
    pub fn operation_scope(self) -> openut_runtime::operations::Scope {
        let operations = self.operations();
        openut_runtime::operations::Scope {
            pairing: operations.contains(&TrialOperation::Pairing),
            setup: operations.contains(&TrialOperation::Setup),
            power: operations.contains(&TrialOperation::Power),
        }
    }

    pub fn operations(self) -> &'static [TrialOperation] {
        TRIALS[self.trial as usize].operations
    }

    pub fn allows(self, id: CommandId) -> bool {
        self.operations()
            .iter()
            .any(|operation| operation.commands().contains(&id))
    }

    /// Returns IDs in operation order, listing shared commands only once.
    pub fn commands(self) -> Vec<CommandId> {
        let mut commands = Vec::new();
        for operation in self.operations() {
            for &id in operation.commands() {
                if !commands.contains(&id) {
                    commands.push(id);
                }
            }
        }
        commands
    }

    pub fn startup_lines(self) -> Vec<String> {
        let mut lines = vec![format!("試す範囲　--try {}", self.trial.as_str())];
        for &operation in self.operations() {
            let commands = operation
                .commands()
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>()
                .join("、");
            lines.push(format!("{}　{commands}", operation.startup_label()));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use openut_command::COMMANDS;

    const COMMAND_DESIGN: &str = include_str!("../../docs/design/commands.md");
    const SCOPE_DESIGN: &str = include_str!("../../docs/design/mvp-integrated.md");
    const TRIAL_NAMES: [(Trial, &str); 5] = [
        (Trial::K4, "K4"),
        (Trial::K5, "K5"),
        (Trial::K6, "K6"),
        (Trial::W14, "W14"),
        (Trial::Mvp, "MVP"),
    ];

    fn command_tokens(text: &str) -> Vec<&str> {
        text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
            .filter(|token| token.starts_with("TC-") || token.starts_with("DC-"))
            .collect()
    }

    fn documented_scope(name: &str) -> BTreeSet<&str> {
        let section = COMMAND_DESIGN
            .split_once("### 8.3 ")
            .expect("trial scopes have a documented section")
            .1;
        let row = section
            .lines()
            .find(|line| line.starts_with(&format!("| `{name}` |")))
            .expect("each supported trial has a documented row");
        if name == "MVP" {
            assert!(row.contains("上の全部"));
            return ["K4", "K5", "K6", "W14"]
                .into_iter()
                .flat_map(documented_scope)
                .collect();
        }
        let mut commands = BTreeSet::new();
        if name != "K4" {
            assert!(row.contains("K4 の並び"));
            commands.extend(documented_scope("K4"));
        }
        commands.extend(
            command_tokens(row)
                .into_iter()
                // DC-01 is the carrier named in K4's prose, not a scoped operation.
                .filter(|id| name != "K4" || *id != "DC-01"),
        );
        commands
    }

    #[test]
    fn five_trial_scopes_match_the_documented_command_sets() {
        for (trial, name) in TRIAL_NAMES {
            assert_eq!(trial.as_str(), name);
            let expected = documented_scope(name);
            let actual: BTreeSet<_> = trial
                .scope()
                .commands()
                .into_iter()
                .map(CommandId::as_str)
                .collect();
            assert_eq!(actual, expected, "{name}");
            for spec in COMMANDS {
                assert_eq!(
                    trial.scope().allows(spec.id),
                    expected.contains(spec.id.as_str()),
                    "{name}: {}",
                    spec.id.as_str(),
                );
            }
        }
    }

    #[test]
    fn every_trial_inherits_tracking_and_deduplicates_shared_setup_commands() {
        let tracking = Trial::K4.scope().commands();
        for (trial, name) in TRIAL_NAMES {
            let commands = trial.scope().commands();
            assert!(commands.starts_with(&tracking), "{name}");
            let unique: BTreeSet<_> = commands.iter().collect();
            assert_eq!(commands.len(), unique.len(), "{name}");
        }
        assert_eq!(Trial::K6.scope().commands().len(), 17);
        assert_eq!(
            Trial::K6.scope().operations(),
            &[TrialOperation::Tracking, TrialOperation::Setup],
        );
        let mvp = Trial::Mvp.scope();
        assert_eq!(mvp.commands().len(), 22);
        assert_eq!(
            mvp.operation_scope(),
            openut_runtime::operations::Scope {
                pairing: true,
                setup: true,
                power: true
            },
        );
        assert_eq!(mvp.startup_lines().len(), 5);
    }

    #[test]
    fn startup_wake_is_in_every_tracking_scope_without_authorizing_other_dongle_commands() {
        use CommandId::*;
        for ((trial, name), count) in TRIAL_NAMES.into_iter().zip([13, 17, 17, 14, 22]) {
            let scope = trial.scope();
            assert_eq!(scope.commands().len(), count, "{name}");
            assert!(
                scope.commands().starts_with(&[Dc04w, Dc03w, Dc03p]),
                "{name}"
            );
            for id in [Dc03b, Dc03d, Dc02, Dc05, Dc14, Dc17, Tc22] {
                assert!(!scope.allows(id), "{name}: {id}");
            }
        }
        for id in [Dc04, Dc03a, Dc03c, Dc03e] {
            assert!(!Trial::K4.scope().allows(id));
        }
    }

    #[test]
    fn startup_lines_use_the_documented_operation_labels_and_command_order() {
        let tracking_row = SCOPE_DESIGN
            .lines()
            .find(|line| line.starts_with("| `K4` |"))
            .expect("the integrated design lists the tracking scope");
        assert_eq!(
            command_tokens(tracking_row)
                .into_iter()
                .filter(|id| *id != "DC-01")
                .collect::<Vec<_>>(),
            Trial::K4
                .scope()
                .commands()
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
        );
        let examples = SCOPE_DESIGN
            .lines()
            .find(|line| line.starts_with("- **起動の最初に書く**"))
            .expect("startup examples are documented");
        for (trial, name) in TRIAL_NAMES {
            let scope = trial.scope();
            let lines = scope.startup_lines();
            assert_eq!(lines[0], format!("試す範囲　--try {name}"));
            assert_eq!(lines.len(), 1 + scope.operations().len());
            let mut printed = BTreeSet::new();
            for (&operation, line) in scope.operations().iter().zip(&lines[1..]) {
                let documented = examples
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .find(|example| example.starts_with(operation.startup_label()))
                    .expect("each operation has a startup example");
                assert!(line.starts_with(&format!("{}　", operation.startup_label())));
                let listed = command_tokens(line);
                assert_eq!(listed, command_tokens(documented), "{name}");
                assert_eq!(
                    listed,
                    operation
                        .commands()
                        .iter()
                        .map(|id| id.as_str())
                        .collect::<Vec<_>>(),
                    "{name}",
                );
                printed.extend(listed);
            }
            assert_eq!(printed, documented_scope(name), "{name}");
        }
    }
}
