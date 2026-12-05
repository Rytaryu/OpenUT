#[allow(unsafe_code)]
pub(super) fn attach_parent() {
    // SAFETY: ATTACH_PARENT_PROCESS is the documented sentinel, not a pointer.
    // This changes only this process's console attachment. Failure (including
    // no parent console or an existing attachment) leaves normal dispatch usable.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        )
    };
}
