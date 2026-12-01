//! Reads the Windows client-area animation preference.

use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};

#[allow(unsafe_code)]
pub(super) fn animations_enabled() -> bool {
    let mut enabled = 0_i32;
    // SAFETY: this read-only action writes a Win32 BOOL into the supplied, live i32.
    let success = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    success != 0 && enabled != 0
}
