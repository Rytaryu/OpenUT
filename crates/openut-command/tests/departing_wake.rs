#![cfg(feature = "unverified-commands")]

use openut_command::{PairingSlot, wake_departing_slot};

#[test]
fn departure_wake_selects_exactly_the_announcing_slot() {
    for index in 0..5 {
        let slot = PairingSlot::new(index).expect("valid synthetic slot");
        let report = wake_departing_slot(slot);
        let mut expected = [0; 64];
        expected[..4].copy_from_slice(&[0x1d, 9, 2, 1]);
        expected[4 + usize::from(index)] = 1;
        assert_eq!(report.as_bytes_for_transport(), &expected);
        assert_eq!(format!("{report:?}"), "Report(<redacted>)");
    }
    for index in 5..=u8::MAX {
        assert!(PairingSlot::new(index).is_none());
    }
}
