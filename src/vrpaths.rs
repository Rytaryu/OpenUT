//! Strict, read-only decoding of SteamVR's shared path registry.

use std::fs;
use std::io;
use std::path::Path;

use serde_json::Value;

#[cfg(windows)]
mod native_windows;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadError {
    Io(io::ErrorKind),
    Encoding,
    Json,
}

pub(crate) fn read(path: &Path) -> Result<Value, ReadError> {
    let bytes = fs::read(path).map_err(|error| ReadError::Io(error.kind()))?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Value, ReadError> {
    #[cfg(windows)]
    {
        let code_page = code_page();
        parse_with(bytes, |bytes| native_windows::first_char(bytes, code_page))
    }
    #[cfg(not(windows))]
    {
        parse_with(bytes, |_| None)
    }
}

/// A valid UTF-8 document is authoritative. For legacy output, each JSON string
/// must use one encoding; different strings may use UTF-8 and the current ACP.
/// A mixed string is ambiguous and must not turn into a different driver path.
fn parse_with(
    bytes: &[u8],
    mut legacy: impl FnMut(&[u8]) -> Option<(char, usize)>,
) -> Result<Value, ReadError> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    if let Ok(text) = std::str::from_utf8(bytes) {
        return serde_json::from_str(text).map_err(|_| ReadError::Json);
    }
    let mut decoded = String::with_capacity(bytes.len());
    let mut in_string = false;
    let mut utf8 = false;
    let mut ansi = false;
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte.is_ascii() {
            decoded.push(char::from(byte));
            index += 1;
            match byte {
                b'"' => {
                    in_string = !in_string;
                    utf8 = false;
                    ansi = false;
                }
                b'\\' if in_string => {
                    // Only ASCII JSON escape syntax is allowed. A DBCS trail
                    // byte 0x5c is consumed with its lead byte below instead.
                    let escaped = *bytes.get(index).ok_or(ReadError::Json)?;
                    if !escaped.is_ascii() {
                        return Err(ReadError::Json);
                    }
                    decoded.push(char::from(escaped));
                    index += 1;
                }
                _ => {}
            }
            continue;
        }
        if !in_string {
            return Err(ReadError::Encoding);
        }
        let remaining = &bytes[index..];
        let (character, length) = if let Some(found) = utf8_char(remaining) {
            utf8 = true;
            found
        } else {
            ansi = true;
            legacy(remaining).ok_or(ReadError::Encoding)?
        };
        if (utf8 && ansi)
            || character.is_ascii()
            || length == 0
            || length > 4
            || length > remaining.len()
        {
            return Err(ReadError::Encoding);
        }
        decoded.push(character);
        index += length;
    }
    serde_json::from_str(&decoded).map_err(|_| ReadError::Json)
}

fn utf8_char(bytes: &[u8]) -> Option<(char, usize)> {
    let length = match *bytes.first()? {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return None,
    };
    let text = std::str::from_utf8(bytes.get(..length)?).ok()?;
    Some((text.chars().next()?, length))
}

#[cfg(windows)]
fn code_page() -> u32 {
    #[cfg(test)]
    if let Some(code_page) = TEST_CODE_PAGE.with(std::cell::Cell::get) {
        return code_page;
    }
    native_windows::current_code_page()
}

#[cfg(all(windows, test))]
thread_local! {
    static TEST_CODE_PAGE: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// A per-thread fixture override; parallel tests never change the process ACP.
#[cfg(all(windows, test))]
pub(crate) fn with_code_page<T>(code_page: u32, operation: impl FnOnce() -> T) -> T {
    struct Restore(Option<u32>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_CODE_PAGE.with(|value| value.set(self.0));
        }
    }
    let _restore = Restore(TEST_CODE_PAGE.with(|value| value.replace(Some(code_page))));
    operation()
}

#[cfg(all(windows, test))]
pub(crate) fn fixture_bytes(text: &str, code_page: u32) -> Vec<u8> {
    native_windows::encode(text, code_page).expect("synthetic fixture fits its explicit code page")
}

#[cfg(test)]
mod tests;
