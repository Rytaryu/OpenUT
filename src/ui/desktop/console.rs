#[allow(unsafe_code)]
pub(super) fn detach() {
    // SAFETY: FreeConsole takes no arguments and detaches only the calling process.
    // A process started without a console can continue when the call returns zero.
    unsafe { windows_sys::Win32::System::Console::FreeConsole() };
}
