//! Windows path equality without linguistic normalization or character expansion.

use std::path::Path;

#[cfg(windows)]
#[path = "windows_path/ordinal_windows.rs"]
mod ordinal_windows;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CompareError {
    InvalidPath,
    TooLong,
    #[cfg(any(windows, test))]
    Unavailable,
}

pub(crate) fn units(path: &Path) -> Result<Vec<u16>, CompareError> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        Ok(path.as_os_str().encode_wide().collect())
    }
    #[cfg(not(windows))]
    {
        path.to_str()
            .map(|path| path.encode_utf16().collect())
            .ok_or(CompareError::InvalidPath)
    }
}

fn validate_length(length: usize) -> Result<(), CompareError> {
    if length > 32_767 {
        Err(CompareError::TooLong)
    } else {
        Ok(())
    }
}

fn trimmed(input: &[u16]) -> Result<&[u16], CompareError> {
    if input.is_empty() || input.contains(&0) {
        return Err(CompareError::InvalidPath);
    }
    let end = input
        .iter()
        .rposition(|unit| !matches!(*unit, 47 | 92))
        .map_or(0, |index| index + 1);
    if end == 0 {
        return Err(CompareError::InvalidPath);
    }
    Ok(&input[..end])
}

pub(crate) fn equal(left: &[u16], right: &[u16]) -> Result<bool, CompareError> {
    equal_with(left, right, ordinal_equal)
}

pub(crate) fn equal_with(
    left: &[u16],
    right: &[u16],
    compare: impl Fn(&[u16], &[u16]) -> Result<bool, CompareError>,
) -> Result<bool, CompareError> {
    let left = trimmed(left)?;
    let right = trimmed(right)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    validate_length(left.len())?;
    let normalize = |input: &[u16]| {
        input
            .iter()
            .map(|&unit| if unit == 47 { 92 } else { unit })
            .collect::<Vec<_>>()
    };
    compare(&normalize(left), &normalize(right))
}

#[cfg(windows)]
fn ordinal_equal(left: &[u16], right: &[u16]) -> Result<bool, CompareError> {
    ordinal_windows::equal(left, right)
}

#[cfg(not(windows))]
fn ordinal_equal(left: &[u16], right: &[u16]) -> Result<bool, CompareError> {
    // Non-Windows builds retain ASCII-only case comparison. Native Unicode
    // semantics are checked on Windows; portable routing tests inject a comparator.
    let ascii = |unit: &u16| {
        if (97..=122).contains(unit) {
            *unit - 32
        } else {
            *unit
        }
    };
    Ok(left.iter().map(ascii).eq(right.iter().map(ascii)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Explicit synthetic case pairs for portable routing tests, not a Unicode table.
    pub(crate) fn fixture_equal(left: &[u16], right: &[u16]) -> Result<bool, CompareError> {
        equal_with(left, right, |left, right| {
            let fixture = |unit: &u16| match *unit {
                97..=122 => *unit - 32,
                0x00e9 => 0x00c9,
                0x00e4 => 0x00c4,
                other => other,
            };
            Ok(left.iter().map(fixture).eq(right.iter().map(fixture)))
        })
    }

    #[test]
    fn normalizes_only_separators_and_trailing_separators_before_comparing() {
        let left: Vec<_> = r"C:\Apps\Équipe\".encode_utf16().collect();
        let right: Vec<_> = "c:/apps/équipe/".encode_utf16().collect();
        assert_eq!(fixture_equal(&left, &right), Ok(true));
        assert_eq!(
            fixture_equal(
                &"Straße".encode_utf16().collect::<Vec<_>>(),
                &"STRASSE".encode_utf16().collect::<Vec<_>>()
            ),
            Ok(false)
        );
        assert_eq!(
            equal_with(&left, &right, |_, _| Err(CompareError::Unavailable)),
            Err(CompareError::Unavailable)
        );
    }

    #[test]
    fn invalid_input_and_oversized_lengths_stop_before_the_platform_call() {
        for invalid in [&[][..], &[0][..], &[47][..]] {
            assert_eq!(
                equal_with(invalid, &[65], |_, _| panic!(
                    "invalid input reached comparison"
                )),
                Err(CompareError::InvalidPath)
            );
        }
        assert_eq!(validate_length(32_767), Ok(()));
        assert_eq!(validate_length(32_768), Err(CompareError::TooLong));
        let oversized = vec![65; 32_768];
        assert_eq!(
            equal_with(&oversized, &oversized, |_, _| panic!(
                "oversized input reached comparison"
            )),
            Err(CompareError::TooLong)
        );
        assert_eq!(
            equal_with(&oversized, &oversized[..32_767], |_, _| panic!(
                "different lengths reached comparison"
            )),
            Ok(false)
        );
        assert_eq!(
            equal_with(&oversized[..32_767], &oversized[..32_767], |_, _| Ok(true)),
            Ok(true)
        );
    }

    #[test]
    fn path_separators_are_backslashes_and_different_lengths_never_reach_the_platform() {
        let left: Vec<_> = "C:/Apps/".encode_utf16().collect();
        let right: Vec<_> = r"C:\Apps".encode_utf16().collect();
        assert_eq!(
            equal_with(&left, &right, |a, b| {
                assert_eq!(a, &r"C:\Apps".encode_utf16().collect::<Vec<_>>());
                assert_eq!(a, b);
                Ok(true)
            }),
            Ok(true)
        );
        assert_eq!(
            equal_with(&[65], &[65, 66], |_, _| panic!(
                "different lengths reached comparison"
            )),
            Ok(false)
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_ordinal_case_comparison_preserves_distinct_expansion_paths() {
        for (left, right, expected) in [
            ("Équipe", "équipe", true),
            ("Ärea", "ärea", true),
            ("Straße", "STRASSE", false),
            ("ʏ", "Y", false),
            ("é", "e\u{0301}", false),
        ] {
            assert_eq!(
                equal(
                    &left.encode_utf16().collect::<Vec<_>>(),
                    &right.encode_utf16().collect::<Vec<_>>()
                ),
                Ok(expected)
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_path_conversion_preserves_distinct_unpaired_utf16_units() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use std::path::PathBuf;

        let left = [67, 58, 92, 0xd800];
        let right = [67, 58, 92, 0xd801];
        assert_eq!(
            units(&PathBuf::from(OsString::from_wide(&left))),
            Ok(left.to_vec())
        );
        assert_eq!(
            units(&PathBuf::from(OsString::from_wide(&right))),
            Ok(right.to_vec())
        );
        assert_ne!(equal(&left, &right), Ok(true));
    }
}
