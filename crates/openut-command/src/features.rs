//! The documented command-to-feature table and default availability (D-271).

use crate::{CommandId, CommandSpec};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Tracking,
    Pairing,
    Setup,
    Power,
    HostWifiQuery,
}

impl Operation {
    pub const ALL: [Self; 5] = [
        Self::Tracking,
        Self::Pairing,
        Self::Setup,
        Self::Power,
        Self::HostWifiQuery,
    ];

    pub const fn commands(self) -> &'static [CommandId] {
        use CommandId::*;
        match self {
            Self::Tracking => &[
                Dc04w, Dc03w, Dc03p, Tc05, Tc08, Tc07, Tc06, Tc11, Tc09, Tc02, Tc10, Tc14, Tc12,
            ],
            Self::Pairing => &[Dc04, Dc03a, Dc03c, Dc03e],
            Self::Setup => &[Tc50, Tc09, Tc11, Tc02m, Tc34, Tc33],
            Self::Power => &[Tc41],
            Self::HostWifiQuery => &[Tc09, Tc22],
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tracking => "トラッキング",
            Self::Pairing => "ペアリング",
            Self::Setup => "セットアップ",
            Self::Power => "電源の操作",
            Self::HostWifiQuery => "ホストへの問い合わせ",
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
        Self(0b1_1111)
    }

    /// All documented operations are available in every build. Historical build,
    /// opt-in and audit metadata inputs are retained for source compatibility.
    /// Command admission still uses the fixed operation table in `allows`.
    pub fn available(_release: bool, _unconfirmed: bool, _catalog: &[CommandSpec]) -> Self {
        Self::all()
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

    #[test]
    fn every_build_and_legacy_flag_enable_all_operations_without_confirmations() {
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
        for catalog in [COMMANDS, unconfirmed.as_slice(), confirmed.as_slice()] {
            for release in [false, true] {
                for legacy_opt_in in [false, true] {
                    let available = FeatureSet::available(release, legacy_opt_in, catalog);
                    assert_eq!(available.operations(), Operation::ALL);
                    assert_eq!(available.commands(), FeatureSet::all().commands());
                    for operation in Operation::ALL {
                        for &id in operation.commands() {
                            assert!(available.allows(id), "{id}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn historical_catalog_shape_does_not_disable_default_operations() {
        let mut historical = COMMANDS.to_vec();
        for spec in &mut historical {
            spec.owner_confirmation = None;
        }
        historical[0].risk = Risk::Unknown;
        historical[1].risk = Risk::ProhibitedRestart;
        historical.push(historical[0]);
        historical.remove(2);
        for catalog in [historical.as_slice(), &[]] {
            for release in [false, true] {
                for legacy_opt_in in [false, true] {
                    assert_eq!(
                        FeatureSet::available(release, legacy_opt_in, catalog),
                        FeatureSet::all()
                    );
                }
            }
        }
    }

    #[test]
    fn default_availability_still_rejects_commands_outside_the_feature_table() {
        let available = FeatureSet::available(true, false, COMMANDS);
        for spec in COMMANDS {
            let documented = Operation::ALL
                .into_iter()
                .any(|operation| operation.commands().contains(&spec.id));
            assert_eq!(available.allows(spec.id), documented, "{}", spec.id);
        }
        assert!(!available.allows(CommandId::Dc01));
        assert!(!available.allows(CommandId::Dc02));
        assert!(!available.allows(CommandId::Tc02x));
    }

    #[test]
    fn host_wifi_query_is_enabled_without_confirmation_and_remains_separate() {
        assert_eq!(
            Operation::HostWifiQuery.commands(),
            &[CommandId::Tc09, CommandId::Tc22]
        );
        assert!(!Operation::Tracking.commands().contains(&CommandId::Tc22));
        let available = FeatureSet::available(true, false, COMMANDS);
        assert!(available.contains(Operation::Tracking));
        assert!(available.contains(Operation::HostWifiQuery));
        assert!(available.allows(CommandId::Tc22));
        let tracking = available.restricted_to(&[Operation::Tracking]);
        assert!(!tracking.allows(CommandId::Tc22));
    }

    #[test]
    fn tc41_is_the_only_owner_confirmed_command_in_the_current_catalog() {
        let proof = Some(OwnerConfirmation {
            date: "2026-12-05",
            issue_or_pr: 629,
        });
        for spec in COMMANDS {
            let expected = if spec.id == CommandId::Tc41 {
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
    }

    #[test]
    fn labels_and_unique_commands_keep_the_documented_operation_order() {
        let all = FeatureSet::all();
        assert_eq!(all.operations(), Operation::ALL);
        assert_eq!(
            all.labels(),
            [
                "トラッキング",
                "ペアリング",
                "セットアップ",
                "電源の操作",
                "ホストへの問い合わせ"
            ]
        );
        let commands = all.commands();
        assert_eq!(commands.len(), 23);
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
