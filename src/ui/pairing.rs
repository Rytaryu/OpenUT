//! The UI carries the slot revision and identity from the rendered snapshot to the runtime.

use openut_core::tracker::Serial;
use openut_runtime::pairing::{PairingAction, PairingView, UnpairKind};

pub(super) fn row_action(view: &PairingView, serial: Option<&Serial>) -> Option<PairingAction> {
    let serial = serial?;
    let mut matching = view.slots.iter().filter_map(|slot| {
        let action = slot.unpair_action()?;
        match &action {
            PairingAction::Unpair {
                kind: UnpairKind::Named(known),
                ..
            } if known == serial => Some(action),
            _ => None,
        }
    });
    let action = matching.next()?;
    matching.next().is_none().then_some(action)
}

#[cfg(test)]
mod tests {
    use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput, UnpairEntry};
    use openut_runtime::{ConnId, Slot};

    use super::*;

    #[test]
    fn row_unpair_is_named_and_uses_the_rendered_identity_and_revision() {
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        assert_eq!(pairing.view().slots[2].unpair, UnpairEntry::None);
        let serial = Serial("SYNTHETIC-A0001".to_owned());
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            Ok(()),
        );
        let rendered = pairing.view();
        assert_eq!(rendered.slots[2].unpair, UnpairEntry::Named);
        let expected = PairingAction::Unpair {
            slot,
            rev: rendered.slots[2].rev,
            kind: UnpairKind::Named(serial.clone()),
        };
        assert_eq!(row_action(&rendered, Some(&serial)), Some(expected.clone()));
        assert_eq!(
            row_action(&rendered, Some(&Serial("SYNTHETIC-B0001".to_owned()))),
            None
        );
        pairing.apply(
            2,
            PairingInput::Connected {
                slot,
                conn: ConnId(2),
            },
            Ok(()),
        );
        assert_eq!(row_action(&pairing.view(), Some(&serial)), None);
        assert_eq!(row_action(&rendered, Some(&serial)), Some(expected));
    }

    #[test]
    fn unnamed_slots_have_no_row_action() {
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        pairing.apply(1, PairingInput::IdentityComplete { slot, conn }, Ok(()));
        let view = pairing.view();
        assert_eq!(view.slots[2].unpair, UnpairEntry::Unnamed);
        assert!(view.slots[2].unpair_action().is_some());
        assert_eq!(row_action(&view, None), None);
        assert_eq!(
            row_action(&view, Some(&Serial("SYNTHETIC-0001".to_owned()))),
            None
        );
    }

    #[test]
    fn trial_disabled_does_not_project_even_a_known_slot_action() {
        use openut_runtime::pairing::PairingBlock;

        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        let serial = Serial("SYNTHETIC-0001".to_owned());
        let disabled = Err(PairingBlock::TrialDisabled);
        pairing.apply(0, PairingInput::Connected { slot, conn }, disabled);
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            disabled,
        );
        let view = pairing.view();
        assert_eq!(view.slots[2].unpair, UnpairEntry::None);
        assert_eq!(row_action(&view, Some(&serial)), None);
    }

    #[test]
    fn scope_rejection_preserves_observed_row_metadata_for_another_explicit_attempt() {
        use openut_runtime::pairing::PairingBlock;
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        let serial = Serial("SYNTHETIC-0001".to_owned());
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            Ok(()),
        );
        let shown = row_action(&pairing.view(), Some(&serial)).expect("observed named row");
        pairing.reject_action(PairingBlock::TrialDisabled);
        assert_eq!(pairing.view().blocked, Some(PairingBlock::TrialDisabled));
        assert_eq!(row_action(&pairing.view(), Some(&serial)), Some(shown));
    }
}
