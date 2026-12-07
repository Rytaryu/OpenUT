#[allow(unsafe_code)]
pub(super) fn set_process_id() -> windows::core::Result<()> {
    let id = windows::core::HSTRING::from(openut::installer::APP_USER_MODEL_ID);
    // SAFETY: HSTRING owns the terminated UTF-16 ID for the whole call. The API
    // only sets this process's identity; it creates no COM object. main calls
    // this during startup, before creating any desktop windows or notices.
    unsafe { windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(&id) }
}
