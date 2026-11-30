//! DC-01 transport for K4 trial builders.

use crate::{Report, TrackerAddress};

use super::AssemblyError;

pub(super) fn assemble_text_report(
    target: TrackerAddress,
    prefix: &str,
    value: &str,
) -> Result<Report, AssemblyError> {
    const HEADER_LEN: usize = 12;
    let payload_len = prefix.len() + value.len();
    if payload_len > 15 {
        return Err(AssemblyError::TextTooLong);
    }
    if !value.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return Err(AssemblyError::NonPrintableAscii);
    }

    let mut bytes = [0; 64];
    let frame_len = HEADER_LEN + payload_len;
    bytes[..4].copy_from_slice(&[0x18, frame_len as u8, 0x03, 0x23]);
    bytes[4..9].copy_from_slice(&target.wire_bytes());
    bytes[10] = 1;
    bytes[11] = payload_len as u8;
    let value_start = HEADER_LEN + prefix.len();
    bytes[HEADER_LEN..value_start].copy_from_slice(prefix.as_bytes());
    bytes[value_start..frame_len].copy_from_slice(value.as_bytes());
    Ok(Report::from_encoded(bytes))
}
