//! The one command-to-feature table and the release permission decision (REL-8).

use crate::{CommandId, CommandSpec};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Tracking,
    Pairing,
    Setup,
    Power,
}

impl Operation {
    pub const ALL: [Self; 4] = [Self::Tracking, Self::Pairing, Self::Setup, Self::Power];

    pub const fn commands(self) -> &'static [CommandId] {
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tracking => "トラッキング",
            Self::Pairing => "ペアリング",
            Self::Setup => "セットアップ",
            Self::Power => "電源の操作",
        }
    }
}

/// The immutable permissions shared by UI admission and the final send gate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FeatureSet(u8);

impl FeatureSet {
    pub const fn none() -> Self {
        Self(0)
    }

    pub const fn all() -> Self {
        Self(0b1111)
    }

    /// Release builds ignore the development opt-in. Missing or duplicate catalog
    /// entries, unknown risks, and prohibited risks cannot confirm a feature.
    pub fn available(release: bool, unconfirmed: bool, catalog: &[CommandSpec]) -> Self {
        if !release && unconfirmed {
            return Self::all();
        }
        let mut result = Self::none();
        for operation in Operation::ALL {
            let confirmed = operation.commands().iter().all(|id| {
                let mut matching = catalog.iter().filter(|spec| spec.id == *id);
                matching.next().is_some_and(|spec| {
                    spec.owner_confirmation.is_some() && spec.risk.can_be_confirmed()
                }) && matching.next().is_none()
            });
            if confirmed {
                result.0 |= 1 << operation as u8;
            }
        }
        result
    }

    pub const fn contains(self, operation: Operation) -> bool {
        self.0 & (1 << operation as u8) != 0
    }

    /// Limit an existing permission set, without granting any new operation.
    pub fn restricted_to(self, operations: &[Operation]) -> Self {
        let requested = operations
            .iter()
            .fold(0, |mask, operation| mask | (1 << *operation as u8));
        Self(self.0 & requested)
    }

    pub fn allows(self, command: CommandId) -> bool {
        Operation::ALL
            .into_iter()
            .any(|operation| self.contains(operation) && operation.commands().contains(&command))
    }

    pub fn operations(self) -> Vec<Operation> {
        Operation::ALL
            .into_iter()
            .filter(|operation| self.contains(*operation))
            .collect()
    }

    /// Preserve operation order and list shared commands only once.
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

    pub fn labels(self) -> Vec<&'static str> {
        self.operations()
            .into_iter()
            .map(Operation::label)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{COMMANDS, OwnerConfirmation, Risk};

    fn confirm(catalog: &mut [CommandSpec], operation: Operation) {
        for spec in catalog {
            if operation.commands().contains(&spec.id) {
                spec.owner_confirmation = Some(OwnerConfirmation {
                    date: "2026-01-01",
                    issue_or_pr: 1,
                });
            }
        }
    }

    fn unconfirmed_catalog() -> Vec<CommandSpec> {
        COMMANDS
            .iter()
            .map(|spec| CommandSpec {
                owner_confirmation: None,
                ..*spec
            })
            .collect()
    }

    #[test]
    fn unconfirmed_catalog_is_disabled_and_release_ignores_opt_in() {
        let catalog = unconfirmed_catalog();
        for (release, opt_in, expected) in [
            (true, false, FeatureSet::none()),
            (true, true, FeatureSet::none()),
            (false, false, FeatureSet::none()),
            (false, true, FeatureSet::all()),
        ] {
            assert_eq!(FeatureSet::available(release, opt_in, &catalog), expected);
        }
    }

    #[test]
    fn only_the_approved_power_k6_and_core_k4_commands_have_owner_confirmation() {
        let proof = Some(OwnerConfirmation {
            date: "2026-12-05",
            issue_or_pr: 629,
        });
        let confirmed = [
            CommandId::Tc41,
            CommandId::Tc05,
            CommandId::Tc07,
            CommandId::Tc06,
            CommandId::Tc11,
            CommandId::Tc02,
            CommandId::Tc10,
            CommandId::Tc12,
            CommandId::Tc50,
            CommandId::Tc02m,
            CommandId::Tc34,
            CommandId::Tc33,
        ];
        for spec in COMMANDS {
            let expected = if confirmed.contains(&spec.id) {
                proof
            } else {
                None
            };
            assert_eq!(spec.owner_confirmation, expected, "{}", spec.id);
        }
        assert_eq!(CommandId::Tc41.spec().risk, Risk::UserActionOnly);
        assert_eq!(
            CommandId::Tc41.spec().confidence,
            crate::Confidence::Analysis
        );
        for id in [
            CommandId::Tc50,
            CommandId::Tc02m,
            CommandId::Tc34,
            CommandId::Tc33,
        ] {
            assert_eq!(
                id.spec().confidence,
                crate::Confidence::DeviceAnalysis,
                "{id}"
            );
        }
    }

    #[test]
    fn current_catalog_enables_only_power_without_the_development_opt_in() {
        // Confirming the core commands and K6 commands leaves both operations
        // incomplete: setup still needs TC-09, and tracking needs six more IDs.
        for (release, opt_in) in [(true, false), (true, true), (false, false)] {
            let available = FeatureSet::available(release, opt_in, COMMANDS);
            assert_eq!(available.operations(), [Operation::Power]);
            assert_eq!(available.commands(), [CommandId::Tc41]);
            for spec in COMMANDS {
                assert_eq!(
                    available.allows(spec.id),
                    spec.id == CommandId::Tc41,
                    "{}",
                    spec.id
                );
            }
        }
        assert_eq!(
            FeatureSet::available(false, true, COMMANDS),
            FeatureSet::all()
        );
    }

    #[test]
    fn an_injected_confirmation_enables_only_whole_features() {
        let mut catalog = unconfirmed_catalog();
        confirm(&mut catalog, Operation::Pairing);
        confirm(&mut catalog, Operation::Power);
        // One marked setup command cannot enable the other five commands.
        catalog
            .iter_mut()
            .find(|spec| spec.id == CommandId::Tc50)
            .unwrap()
            .owner_confirmation = Some(OwnerConfirmation {
            date: "2026-01-01",
            issue_or_pr: 1,
        });
        for (release, opt_in) in [(true, false), (true, true), (false, false)] {
            let available = FeatureSet::available(release, opt_in, &catalog);
            assert_eq!(
                available.operations(),
                [Operation::Pairing, Operation::Power]
            );
            assert!(available.allows(CommandId::Dc04));
            assert!(!available.allows(CommandId::Tc50));
            assert!(!available.contains(Operation::Tracking));
        }
        assert_eq!(
            FeatureSet::available(false, true, &catalog),
            FeatureSet::all()
        );
    }

    #[test]
    fn unknown_prohibited_missing_and_duplicate_entries_do_not_confirm_features() {
        let mut catalog = unconfirmed_catalog();
        confirm(&mut catalog, Operation::Tracking);
        // Inject risks as well as proof, independently of future catalog updates.
        for spec in &mut catalog {
            if Operation::Tracking.commands().contains(&spec.id) {
                spec.risk = Risk::StateChanging;
            }
        }
        let unknown = catalog
            .iter_mut()
            .find(|spec| spec.id == CommandId::Tc08)
            .unwrap();
        unknown.risk = Risk::Unknown;
        assert!(!FeatureSet::available(true, true, &catalog).contains(Operation::Tracking));
        catalog
            .iter_mut()
            .find(|spec| spec.id == CommandId::Tc08)
            .unwrap()
            .risk = Risk::StateChanging;
        assert!(FeatureSet::available(true, false, &catalog).contains(Operation::Tracking));
        let index = catalog
            .iter()
            .position(|spec| spec.id == CommandId::Tc05)
            .unwrap();
        catalog[index].risk = Risk::ProhibitedRestart;
        assert!(!FeatureSet::available(true, false, &catalog).contains(Operation::Tracking));
        catalog[index].risk = Risk::StateChanging;
        let duplicate = catalog[index];
        catalog.push(duplicate);
        assert!(!FeatureSet::available(true, false, &catalog).contains(Operation::Tracking));
        catalog.pop();
        catalog.remove(index);
        assert!(!FeatureSet::available(true, false, &catalog).contains(Operation::Tracking));
    }

    #[test]
    fn labels_and_unique_commands_keep_the_documented_operation_order() {
        let all = FeatureSet::all();
        assert_eq!(all.operations(), Operation::ALL);
        assert_eq!(
            all.labels(),
            ["トラッキング", "ペアリング", "セットアップ", "電源の操作"]
        );
        let commands = all.commands();
        assert_eq!(commands.len(), 22);
        assert!(commands.starts_with(Operation::Tracking.commands()));
        let unique: std::collections::BTreeSet<_> = commands.iter().collect();
        assert_eq!(unique.len(), commands.len());
        for spec in COMMANDS {
            if spec.risk.is_prohibited() {
                assert!(!all.allows(spec.id));
            }
        }
        assert!(!FeatureSet::none().allows(CommandId::Tc41));
    }

    #[test]
    fn restricting_a_permission_set_cannot_authorize_more_commands() {
        let subset = FeatureSet::all().restricted_to(&[Operation::Tracking, Operation::Pairing]);
        assert_eq!(
            subset.operations(),
            [Operation::Tracking, Operation::Pairing]
        );
        assert_eq!(subset.commands().len(), 17);
        assert!(!subset.allows(CommandId::Tc41));
        assert_eq!(
            FeatureSet::none().restricted_to(&Operation::ALL),
            FeatureSet::none()
        );
        assert_eq!(subset.restricted_to(&[]), FeatureSet::none());
        assert_eq!(subset.restricted_to(&Operation::ALL), subset);
    }
}
