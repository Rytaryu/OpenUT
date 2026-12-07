use windows::Win32::Globalization::{
    CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringOrdinal,
};

use super::{CompareError, validate_length};

#[allow(unsafe_code)]
pub(super) fn equal(left: &[u16], right: &[u16]) -> Result<bool, CompareError> {
    if left.len() != right.len() {
        return Ok(false);
    }
    validate_length(left.len())?;
    validate_length(right.len())?;
    // Both borrowed slices remain live for this synchronous call. Their lengths
    // fit i32; the API reads exactly these UTF-16 units and retains no pointers.
    let result = unsafe { CompareStringOrdinal(left, right, true) };
    if result == CSTR_EQUAL {
        Ok(true)
    } else if result == CSTR_LESS_THAN || result == CSTR_GREATER_THAN {
        Ok(false)
    } else {
        Err(CompareError::Unavailable)
    }
}
