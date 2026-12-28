//! The console window Windows opens for a program started from the Start menu.

/// Closes the console window if Windows opened it only for this program.
///
/// The programs stay console programs, so that `openplay cast` can ask for the
/// code in a terminal. Started from the Start menu they would get an empty
/// black window behind their own. A terminal the user started us from has its
/// shell in it too, and is left alone. Call it only when a window will open.
/// Does nothing on other systems.
pub fn close_own_console() {
    #[cfg(windows)]
    windows_console::close_if_alone();
}

#[cfg(windows)]
mod windows_console {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{
        FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle, SetStdHandle,
        CONSOLE_MODE, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };

    pub(super) fn close_if_alone() {
        // Two places are enough to tell "only us" from "someone else too".
        let mut processes = [0_u32; 2];
        // SAFETY: the slice is valid for the call, which writes at most its length.
        if unsafe { GetConsoleProcessList(&mut processes) } != 1 {
            return;
        }
        for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // Closing the console frees these handle numbers for reuse, and a log
            // line must not go to whatever gets one next. A stream redirected to
            // a file is not a console, and keeps working.
            // SAFETY: the handle is this process's own and `mode` outlives the call.
            unsafe {
                let mut mode = CONSOLE_MODE::default();
                if GetStdHandle(which).is_ok_and(|h| GetConsoleMode(h, &mut mode).is_ok()) {
                    let _ = SetStdHandle(which, HANDLE::default());
                }
            }
        }
        // SAFETY: no console handle is used after this; Rust's streams ask for
        // the standard handle on every write and accept that there is none.
        let _ = unsafe { FreeConsole() };
    }
}
