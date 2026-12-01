use std::fmt;
use std::ops::Range;

use crate::record::TrackerLabel;

use super::{PAIRING, TRACKER_DATA};

/// The wire address positions are relative to the normalized report type byte.
const ADDRESSES: [(u8, Range<usize>); 2] = [(TRACKER_DATA, 3..9), (PAIRING, 6..12)];

/// A tracker's opaque five-byte address from a decoded report.
///
/// This value is redacted in debug output.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub struct TrackerAddress([u8; 5]);

pub(crate) fn report_address_range(report_type: u8) -> Option<Range<usize>> {
    let (_, positions) = ADDRESSES.iter().find(|(kind, _)| *kind == report_type)?;
    Some(positions.clone())
}

pub(crate) fn report_address(report: &[u8]) -> Option<&[u8; 6]> {
    report
        .get(report_address_range(*report.first()?)?)?
        .try_into()
        .ok()
}

/// The export encodes its assigned label in the final byte of a synthetic address.
pub(crate) fn anonymized_label(address: &[u8; 6]) -> Option<TrackerLabel> {
    let &[0, 0xa0..=0xaf, 0, 0, 0, index @ 1..=26] = address else {
        return None;
    };
    Some(TrackerLabel(char::from(b'A' + index - 1)))
}

impl TrackerAddress {
    /// Restores an identifier from the private tracker-name table.
    pub const fn from_identifier(identifier: [u8; 5]) -> Self {
        Self(identifier)
    }

    /// Borrows the identifier for transport or the private tracker-name table.
    /// Keep these bytes out of logs and exports.
    pub const fn as_bytes(&self) -> &[u8; 5] {
        &self.0
    }

    pub(super) fn from_address(address: &[u8; 6]) -> Self {
        let &[_, identifier @ ..] = address;
        Self::from_identifier(identifier)
    }

    pub(super) fn slot_hint(self) -> u8 {
        self.0[0] & 0x0f
    }

    pub(super) fn slot_index(self) -> Option<usize> {
        let slot = self.slot_hint();
        (slot < 5).then_some(usize::from(slot))
    }
}

impl fmt::Debug for TrackerAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TrackerAddress(<redacted>)")
    }
}
