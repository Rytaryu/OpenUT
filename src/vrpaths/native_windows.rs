use windows::Win32::Globalization::{
    GetACP, MB_ERR_INVALID_CHARS, MultiByteToWideChar, WC_NO_BEST_FIT_CHARS, WideCharToMultiByte,
};
use windows::core::{BOOL, PCSTR};

#[allow(unsafe_code)]
pub(super) fn current_code_page() -> u32 {
    // This query takes no pointers and does not modify the system code page.
    unsafe { GetACP() }
}

pub(super) fn first_char(bytes: &[u8], code_page: u32) -> Option<(char, usize)> {
    // ACP is explicitly queried rather than assuming CP932 or trying unrelated
    // encodings. Unsupported/stateful code pages fail closed with strict flags.
    for length in 1..=bytes.len().min(4) {
        let source = &bytes[..length];
        let Some(text) = decode(source, code_page) else {
            continue;
        };
        let mut characters = text.chars();
        let character = characters.next()?;
        if characters.next().is_none() && encode(&text, code_page).as_deref() == Some(source) {
            return Some((character, length));
        }
    }
    None
}

#[allow(unsafe_code)]
fn decode(bytes: &[u8], code_page: u32) -> Option<String> {
    if bytes.is_empty() || i32::try_from(bytes.len()).is_err() {
        return None;
    }
    // All slices remain live for synchronous calls. The first call measures
    // UTF-16 units, then the second writes only to that exact-sized allocation.
    // MB_ERR_INVALID_CHARS rejects replacement/dropped input bytes.
    let length = unsafe { MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes, None) };
    let length = usize::try_from(length).ok().filter(|&length| length != 0)?;
    let mut wide = vec![0; length];
    let written =
        unsafe { MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes, Some(&mut wide)) };
    if usize::try_from(written).ok() != Some(length) {
        return None;
    }
    String::from_utf16(&wide).ok()
}

#[allow(unsafe_code)]
pub(super) fn encode(text: &str, code_page: u32) -> Option<Vec<u8>> {
    let wide: Vec<_> = text.encode_utf16().collect();
    if wide.is_empty() || i32::try_from(wide.len()).is_err() {
        return None;
    }
    // UTF-8 is handled directly by the caller. GB18030 requires zero flags and
    // null default-character pointers; exact byte round trips still apply.
    let unicode_page = matches!(code_page, 65001 | 54936);
    let flags = if unicode_page {
        0
    } else {
        WC_NO_BEST_FIT_CHARS
    };
    let mut used_default = BOOL::default();
    let default_pointer = if unicode_page {
        None
    } else {
        Some(&mut used_default as *mut BOOL)
    };
    // Input/output lengths fit i32. Borrowed buffers and the default-character
    // flag stay live for both synchronous calls; no pointers are retained.
    let length = unsafe {
        WideCharToMultiByte(
            code_page,
            flags,
            &wide,
            None,
            PCSTR::null(),
            default_pointer,
        )
    };
    let length = usize::try_from(length).ok().filter(|&length| length != 0)?;
    if used_default.as_bool() {
        return None;
    }
    let mut bytes = vec![0; length];
    used_default = BOOL::default();
    let written = unsafe {
        WideCharToMultiByte(
            code_page,
            flags,
            &wide,
            Some(&mut bytes),
            PCSTR::null(),
            if unicode_page {
                None
            } else {
                Some(&mut used_default)
            },
        )
    };
    if usize::try_from(written).ok() != Some(length) || used_default.as_bool() {
        return None;
    }
    Some(bytes)
}
